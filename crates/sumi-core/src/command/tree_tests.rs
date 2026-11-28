//! Tests for folders and layer masks: every command is applied, checked,
//! undone (the whole tree, masks and selection exactly as before) and
//! redone; invalid requests change nothing.

use std::collections::HashMap;

use super::*;
use crate::brush::ToolKind;
use crate::layer::LayerKind;
use crate::tile::Px;

/// A layer and everything under it, comparable.
#[derive(Debug, PartialEq)]
struct Node {
    id: LayerId,
    props: LayerProps,
    tiles: HashMap<TileKey, Tile>,
    mask: Option<LayerMask>,
    foreign: Option<crate::layer::Foreign>,
    file_extra: crate::layer::FileExtra,
    children: Option<Vec<Node>>,
}

fn node(l: &Layer) -> Node {
    Node {
        id: l.id,
        props: l.props.clone(),
        tiles: l.tiles.clone(),
        mask: l.mask.clone(),
        foreign: l.foreign.clone(),
        file_extra: l.file_extra.clone(),
        children: l.children.as_ref().map(|c| c.iter().map(node).collect()),
    }
}

#[derive(Debug, PartialEq)]
struct State {
    size: (u32, u32),
    layers: Vec<Node>,
    selection: Mask,
}

fn state(ed: &Editor) -> State {
    let d = ed.document();
    State {
        size: (d.width, d.height),
        layers: d.layers.iter().map(node).collect(),
        selection: d.selection().clone(),
    }
}

/// Apply `cmd`, undo (everything as before), redo (everything as after).
fn roundtrip(ed: &mut Editor, cmd: Command) -> Outcome {
    let label = cmd.label();
    let before = state(ed);
    let out = ed.apply(cmd).unwrap();
    let after = state(ed);
    assert_eq!(ed.undo().unwrap(), label);
    assert!(state(ed) == before, "{label}: undo restores everything");
    ed.redo().unwrap();
    assert!(state(ed) == after, "{label}: redo re-applies");
    out
}

/// `cmd` fails, mentions `needle`, and changes nothing.
fn refused(ed: &mut Editor, cmd: Command, needle: &str) {
    let before = state(ed);
    let err = ed.apply(cmd).unwrap_err().to_string();
    assert!(err.contains(needle), "{err:?} should mention {needle:?}");
    assert!(state(ed) == before, "a refused command changes nothing");
}

fn added(out: Outcome) -> LayerId {
    match out {
        Outcome::LayerAdded { layer } => layer,
        _ => panic!("expected a new layer"),
    }
}

fn add_layer(parent: Option<LayerId>, above: Option<LayerId>) -> Command {
    Command::AddLayer {
        name: None,
        above,
        parent,
    }
}

fn add_folder(parent: Option<LayerId>, pass_through: bool) -> Command {
    Command::AddFolder {
        name: None,
        above: None,
        parent,
        pass_through,
    }
}

fn move_to(layer: LayerId, parent: Option<LayerId>, index: usize) -> Command {
    Command::MoveLayer {
        layer,
        parent,
        index,
    }
}

fn fill(layer: LayerId, color: Color, target: Target) -> Command {
    Command::Fill {
        layer,
        color,
        opacity: 1.0,
        target,
    }
}

fn editor(w: u32, h: u32) -> (Editor, LayerId) {
    let doc = Document::new(w, h, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    (Editor::new(doc), id)
}

/// Ids of a sibling list, bottom to top.
fn ids(ed: &Editor, parent: Option<LayerId>) -> Vec<LayerId> {
    ed.document()
        .siblings(parent)
        .unwrap()
        .iter()
        .map(|l| l.id)
        .collect()
}

fn hidden(ed: &Editor, id: LayerId, x: i32, y: i32) -> f32 {
    ed.document()
        .layer(id)
        .unwrap()
        .mask
        .as_ref()
        .unwrap()
        .value(x, y)
}

fn pts(xy: &[(f32, f32)]) -> Vec<StrokePoint> {
    xy.iter()
        .map(|&(x, y)| StrokePoint {
            x,
            y,
            pressure: 1.0,
            tip_angle: None,
        })
        .collect()
}

fn px(ed: &Editor, id: LayerId, x: i32, y: i32) -> Px {
    ed.document().layer(id).unwrap().pixel(x, y)
}

#[test]
fn folders_and_layers_are_added_in_place() {
    let (mut ed, first) = editor(32, 32);
    let f = added(roundtrip(&mut ed, add_folder(None, true)));
    let inner = added(roundtrip(&mut ed, add_layer(Some(f), None)));
    let above = added(roundtrip(&mut ed, add_layer(Some(f), Some(inner))));
    let below_top = added(roundtrip(&mut ed, add_layer(None, Some(first))));
    assert_eq!(ids(&ed, None), [first, below_top, f]);
    assert_eq!(ids(&ed, Some(f)), [inner, above]);
    let doc = ed.document();
    assert!(doc.layer(f).unwrap().is_folder());
    assert!(doc.layer(f).unwrap().props.pass_through);
    assert_eq!(doc.layer(f).unwrap().props.name, format!("图层组{f}"));
    let infos = doc.layer_infos();
    let order: Vec<LayerId> = infos.iter().map(|i| i.id).collect();
    assert_eq!(order, [first, below_top, f, inner, above], "depth first");
    let i = infos.iter().find(|i| i.id == above).unwrap();
    assert_eq!(
        (i.parent, i.index, i.depth, i.kind),
        (Some(f), 1, 1, LayerKind::Raster)
    );
    let fi = infos.iter().find(|i| i.id == f).unwrap();
    assert_eq!(
        (fi.kind, fi.pass_through, fi.children),
        (LayerKind::Folder, true, 2)
    );

    refused(&mut ed, add_layer(Some(first), None), "not a folder");
    refused(&mut ed, add_layer(Some(f), Some(first)), "not in folder");
    refused(&mut ed, add_layer(Some(999), None), "999");
    // nesting is limited like SAI's
    let mut parent = f;
    for _ in 0..9 {
        parent = added(ed.apply(add_folder(Some(parent), false)).unwrap());
    }
    assert_eq!(ed.document().location(parent).unwrap().depth, 9);
    ed.apply(add_layer(Some(parent), None)).unwrap();
    let deepest = added(ed.apply(add_folder(Some(parent), false)).unwrap());
    refused(&mut ed, add_layer(Some(deepest), None), "nested");
}

#[test]
fn moving_layers_into_out_of_and_within_folders() {
    let (mut ed, a) = editor(32, 32);
    let b = added(ed.apply(add_layer(None, None)).unwrap());
    let f = added(ed.apply(add_folder(None, false)).unwrap());
    let g = added(ed.apply(add_folder(Some(f), false)).unwrap());
    roundtrip(&mut ed, move_to(a, Some(f), 0));
    assert_eq!(ids(&ed, Some(f)), [a, g]);
    assert_eq!(ids(&ed, None), [b, f]);
    roundtrip(&mut ed, move_to(b, Some(g), 0));
    assert_eq!(ids(&ed, Some(g)), [b]);
    roundtrip(&mut ed, move_to(a, Some(f), 1)); // reorder inside f
    assert_eq!(ids(&ed, Some(f)), [g, a]);
    roundtrip(&mut ed, move_to(b, None, 1)); // out to the top level, on top
    assert_eq!(ids(&ed, None), [f, b]);
    roundtrip(&mut ed, move_to(f, None, 1));
    assert_eq!(ids(&ed, None), [b, f]);

    refused(&mut ed, move_to(f, Some(f), 0), "into itself");
    refused(&mut ed, move_to(f, Some(g), 0), "into itself");
    refused(&mut ed, move_to(a, Some(b), 0), "not a folder");
    // index = the number of siblings counting the layer itself means "on top"
    roundtrip(&mut ed, move_to(a, Some(f), 2));
    assert_eq!(ids(&ed, Some(f)), [g, a]);
    refused(&mut ed, move_to(a, Some(f), 3), "out of range");
    refused(&mut ed, move_to(a, None, 4), "out of range");
    refused(&mut ed, move_to(77, None, 0), "77");
    // the old form (no parent) still moves within the top level
    let cmd: Command =
        serde_json::from_str(&format!(r#"{{"op":"move_layer","layer":{b},"index":1}}"#)).unwrap();
    roundtrip(&mut ed, cmd);
    assert_eq!(ids(&ed, None), [f, b]);
}

#[test]
fn deleting_a_folder_takes_its_layers_and_undo_brings_them_back() {
    let (mut ed, a) = editor(64, 64);
    let f = added(ed.apply(add_folder(None, false)).unwrap());
    let inner = added(ed.apply(add_layer(Some(f), None)).unwrap());
    ed.apply(fill(inner, Color([10, 20, 30]), Target::Pixels))
        .unwrap();
    ed.apply(Command::AddMask {
        layer: inner,
        init: MaskInit::HideAll,
    })
    .unwrap();
    roundtrip(&mut ed, Command::DeleteLayer { layer: f });
    assert_eq!(ids(&ed, None), [a]);
    ed.undo().unwrap();
    assert_eq!(px(&ed, inner, 5, 5)[3], 1.0);
    assert_eq!(hidden(&ed, inner, 5, 5), 1.0);
    // the last raster layer stays, even through a folder
    ed.apply(Command::DeleteLayer { layer: inner }).unwrap();
    refused(&mut ed, Command::DeleteLayer { layer: a }, "only raster");
    let solo = added(ed.apply(add_layer(Some(f), None)).unwrap());
    ed.apply(Command::DeleteLayer { layer: a }).unwrap();
    refused(&mut ed, Command::DeleteLayer { layer: f }, "only raster");
    refused(&mut ed, Command::DeleteLayer { layer: solo }, "only raster");
}

#[test]
fn pass_through_is_a_folder_property() {
    let (mut ed, a) = editor(16, 16);
    let f = added(ed.apply(add_folder(None, false)).unwrap());
    let set = |layer, pass_through| Command::SetLayer {
        layer,
        name: None,
        opacity: None,
        visible: None,
        blend: None,
        clipping: None,
        pass_through: Some(pass_through),
        locks: None,
        selection_source: None,
    };
    roundtrip(&mut ed, set(f, true));
    assert!(ed.document().layer(f).unwrap().props.pass_through);
    refused(&mut ed, set(a, true), "folders only");
}

#[test]
fn grouping_and_ungrouping_keep_order_and_place() {
    let (mut ed, a) = editor(16, 16);
    let b = added(ed.apply(add_layer(None, None)).unwrap());
    let c = added(ed.apply(add_layer(None, None)).unwrap());
    let d = added(ed.apply(add_layer(None, None)).unwrap());
    let f = added(roundtrip(
        &mut ed,
        Command::GroupLayers {
            layers: vec![c, a],
            name: Some("Group".into()),
        },
    ));
    assert_eq!(ids(&ed, None), [b, f, d], "where the topmost was");
    assert_eq!(ids(&ed, Some(f)), [a, c], "order kept");
    assert_eq!(ed.document().layer(f).unwrap().props.name, "Group");
    refused(
        &mut ed,
        Command::GroupLayers {
            layers: vec![a, b],
            name: None,
        },
        "same folder",
    );
    refused(
        &mut ed,
        Command::GroupLayers {
            layers: vec![b, b],
            name: None,
        },
        "twice",
    );
    refused(
        &mut ed,
        Command::GroupLayers {
            layers: vec![],
            name: None,
        },
        "at least one",
    );
    roundtrip(&mut ed, Command::Ungroup { folder: f });
    assert_eq!(ids(&ed, None), [b, a, c, d]);
    refused(&mut ed, Command::Ungroup { folder: a }, "not a folder");
}

#[test]
fn merging_a_folder_keeps_its_look() {
    let (mut ed, a) = editor(300, 40);
    ed.apply(fill(a, Color([200, 200, 200]), Target::Pixels))
        .unwrap();
    let f = added(ed.apply(add_folder(None, false)).unwrap());
    let x = added(ed.apply(add_layer(Some(f), None)).unwrap());
    let y = added(ed.apply(add_layer(Some(f), None)).unwrap());
    ed.apply(Command::SelectRect {
        x0: 10.0,
        y0: 0.0,
        x1: 280.0,
        y1: 30.0,
        combine: Combine::Replace,
    })
    .unwrap();
    ed.apply(fill(x, Color([20, 120, 220]), Target::Pixels))
        .unwrap();
    ed.apply(Command::Deselect).unwrap();
    ed.apply(Command::Stroke {
        symmetry: None,
        layer: y,
        brush: BrushParams {
            size: 12.0,
            color: Color([250, 30, 30]),
            ..Default::default()
        },
        points: pts(&[(0.0, 20.0), (299.0, 5.0)]),
        target: Target::Pixels,
    })
    .unwrap();
    ed.apply(Command::SetLayer {
        layer: y,
        name: None,
        opacity: Some(0.7),
        visible: None,
        blend: Some(BlendMode::Multiply),
        clipping: Some(true),
        pass_through: None,
        locks: None,
        selection_source: None,
    })
    .unwrap();
    ed.apply(Command::SetLayer {
        layer: f,
        name: None,
        opacity: Some(0.6),
        visible: None,
        blend: Some(BlendMode::Overlay),
        clipping: None,
        pass_through: None,
        locks: None,
        selection_source: None,
    })
    .unwrap();
    ed.apply(Command::AddMask {
        layer: f,
        init: MaskInit::RevealAll,
    })
    .unwrap();
    ed.apply(Command::SelectRect {
        x0: 0.0,
        y0: 0.0,
        x1: 50.0,
        y1: 40.0,
        combine: Combine::Replace,
    })
    .unwrap();
    ed.apply(fill(f, Color([128, 128, 128]), Target::Mask))
        .unwrap();
    ed.apply(Command::Deselect).unwrap();
    let before = ed.document().render_rgba8();
    roundtrip(&mut ed, Command::MergeFolder { folder: f });
    let doc = ed.document();
    let merged = doc.layer(f).unwrap();
    assert!(!merged.is_folder() && merged.mask.is_some());
    assert_eq!(merged.props.blend, BlendMode::Overlay);
    // exact up to the merged layer being rounded to the stored grid
    let after = doc.render_rgba8();
    let off = after.iter().zip(&before).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(off <= Some(1), "a normal folder merges exactly: {off:?}");
    refused(&mut ed, Command::MergeFolder { folder: a }, "not a folder");
}

#[test]
fn painting_and_moving_pixels_refuse_folders() {
    let (mut ed, _) = editor(32, 32);
    let f = added(ed.apply(add_folder(None, false)).unwrap());
    let brush = BrushParams::default();
    let points = pts(&[(2.0, 2.0), (20.0, 20.0)]);
    for cmd in [
        Command::Stroke {
            symmetry: None,
            layer: f,
            brush,
            points,
            target: Target::Pixels,
        },
        fill(f, Color::BLACK, Target::Pixels),
        Command::Clear {
            layer: f,
            target: Target::Pixels,
        },
        Command::MovePixels {
            layer: f,
            dx: 1,
            dy: 0,
        },
        Command::FlipLayer {
            layer: f,
            horizontal: true,
        },
        Command::RotateLayer90 {
            layer: f,
            clockwise: true,
        },
        Command::SelectFromLayerOpacity {
            layer: f,
            combine: Combine::Replace,
        },
        Command::ApplyMask { layer: f },
    ] {
        refused(&mut ed, cmd, "folder");
    }
}

#[test]
fn masks_are_added_removed_applied_inverted_and_switched() {
    let (mut ed, a) = editor(64, 64);
    ed.apply(fill(a, Color([255, 0, 0]), Target::Pixels))
        .unwrap();
    roundtrip(
        &mut ed,
        Command::AddMask {
            layer: a,
            init: MaskInit::RevealAll,
        },
    );
    assert!(
        ed.document()
            .layer(a)
            .unwrap()
            .mask
            .as_ref()
            .unwrap()
            .hide
            .tiles
            .is_empty()
    );
    refused(
        &mut ed,
        Command::AddMask {
            layer: a,
            init: MaskInit::HideAll,
        },
        "already has a mask",
    );
    roundtrip(&mut ed, Command::InvertMask { layer: a });
    assert_eq!(hidden(&ed, a, 63, 63), 1.0);
    assert_eq!(hidden(&ed, a, 64, 64), 0.0, "only the canvas");
    assert_eq!(&ed.document().render_rgba8()[0..4], &[255, 255, 255, 255]);
    roundtrip(
        &mut ed,
        Command::SetMaskEnabled {
            layer: a,
            enabled: false,
        },
    );
    assert_eq!(&ed.document().render_rgba8()[0..4], &[255, 0, 0, 255]);
    let info = ed.document().layer_infos()[0].clone();
    assert!(info.has_mask && !info.mask_enabled);
    roundtrip(&mut ed, Command::DeleteMask { layer: a });
    refused(&mut ed, Command::DeleteMask { layer: a }, "no mask");
    refused(&mut ed, Command::InvertMask { layer: a }, "no mask");
    refused(&mut ed, Command::ApplyMask { layer: a }, "no mask");
    refused(
        &mut ed,
        Command::AddMask {
            layer: a,
            init: MaskInit::FromSelection,
        },
        "nothing is selected",
    );

    // from a soft selection: the selected part stays visible
    ed.apply(Command::SelectRect {
        x0: 0.0,
        y0: 0.0,
        x1: 10.5,
        y1: 64.0,
        combine: Combine::Replace,
    })
    .unwrap();
    roundtrip(
        &mut ed,
        Command::AddMask {
            layer: a,
            init: MaskInit::FromSelection,
        },
    );
    assert_eq!(hidden(&ed, a, 5, 5), 0.0);
    assert_eq!(hidden(&ed, a, 10, 5), 0.5);
    assert_eq!(hidden(&ed, a, 30, 5), 1.0);
    ed.apply(Command::Deselect).unwrap();
    // applying bakes it into the pixels with GrazySAI's rounding
    roundtrip(&mut ed, Command::ApplyMask { layer: a });
    let doc = ed.document();
    assert!(doc.layer(a).unwrap().mask.is_none());
    assert_eq!(px(&ed, a, 5, 5), [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(px(&ed, a, 10, 5), [0.5, 0.0, 0.0, 0.5]);
    assert_eq!(px(&ed, a, 30, 5), [0.0; 4]);
    assert!(
        !doc.layer(a).unwrap().tiles.is_empty(),
        "tiles with paint stay"
    );
}

fn mask_stroke(layer: LayerId, tool: ToolKind, color: Color) -> Command {
    Command::Stroke {
        symmetry: None,
        layer,
        brush: BrushParams {
            size: 9.0,
            color,
            ..tool.preset()
        },
        points: pts(&[(4.0, 30.0), (290.0, 30.0)]),
        target: Target::Mask,
    }
}

#[test]
fn mask_strokes_hide_reveal_and_respect_the_selection() {
    let (mut ed, a) = editor(300, 60);
    ed.apply(fill(a, Color([0, 0, 255]), Target::Pixels))
        .unwrap();
    refused(
        &mut ed,
        mask_stroke(a, ToolKind::Pencil, Color::BLACK),
        "no mask",
    );
    ed.apply(Command::AddMask {
        layer: a,
        init: MaskInit::RevealAll,
    })
    .unwrap();
    let pixels = ed.document().layer(a).unwrap().tiles.clone();
    // black hides along the line (pencil density 1 → fully)
    roundtrip(&mut ed, mask_stroke(a, ToolKind::Pencil, Color::BLACK));
    assert!(hidden(&ed, a, 100, 30) > 0.99);
    assert_eq!(hidden(&ed, a, 100, 50), 0.0);
    assert_eq!(
        ed.document().layer(a).unwrap().tiles,
        pixels,
        "pixels untouched"
    );
    let at = |ed: &Editor, x: usize, y: usize| {
        let p = ed.document().render_rgba8();
        let o = (y * 300 + x) * 4;
        [p[o], p[o + 1], p[o + 2], p[o + 3]]
    };
    assert!(at(&ed, 100, 30)[0] >= 254, "hidden shows the paper");
    // gray hides halfway towards its value; the eraser reveals
    ed.apply(Command::Clear {
        layer: a,
        target: Target::Mask,
    })
    .unwrap();
    roundtrip(
        &mut ed,
        mask_stroke(a, ToolKind::Pencil, Color([128, 128, 128])),
    );
    let gray = hidden(&ed, a, 100, 30);
    assert!((gray - 127.0 / 255.0).abs() < 0.01, "{gray}");
    roundtrip(&mut ed, mask_stroke(a, ToolKind::Eraser, Color::BLACK));
    assert!(hidden(&ed, a, 100, 30) < 0.01);
    // mixing tools paint plain coverage on a mask
    roundtrip(&mut ed, mask_stroke(a, ToolKind::Brush, Color::BLACK));
    assert!(hidden(&ed, a, 100, 30) > 0.5);
    // with a selection only the selected part changes
    ed.apply(Command::Clear {
        layer: a,
        target: Target::Mask,
    })
    .unwrap();
    ed.apply(Command::SelectRect {
        x0: 0.0,
        y0: 0.0,
        x1: 150.0,
        y1: 60.0,
        combine: Combine::Replace,
    })
    .unwrap();
    roundtrip(&mut ed, mask_stroke(a, ToolKind::Pencil, Color::BLACK));
    assert!(hidden(&ed, a, 100, 30) > 0.99);
    assert_eq!(hidden(&ed, a, 200, 30), 0.0);
}

#[test]
fn mask_stroke_preview_matches_commit() {
    let (mut ed, a) = editor(300, 60);
    ed.apply(fill(a, Color([0, 160, 60]), Target::Pixels))
        .unwrap();
    let f = added(ed.apply(add_folder(None, false)).unwrap());
    ed.apply(move_to(a, Some(f), 0)).unwrap();
    ed.apply(Command::AddMask {
        layer: a,
        init: MaskInit::RevealAll,
    })
    .unwrap();
    ed.apply(Command::SelectRect {
        x0: 20.0,
        y0: 0.0,
        x1: 270.5,
        y1: 60.0,
        combine: Combine::Replace,
    })
    .unwrap();
    for (tool, color) in [
        (ToolKind::Pencil, Color([40, 40, 40])),
        (ToolKind::Watercolor, Color::BLACK),
        (ToolKind::Eraser, Color::BLACK),
    ] {
        let Command::Stroke {
            brush,
            points,
            target,
            ..
        } = mask_stroke(a, tool, color)
        else {
            unreachable!()
        };
        let doc = ed.document().clone();
        let mut b = crate::StrokeBuilder::for_target(brush.clone(), &doc, target).unwrap();
        for &p in &points {
            b.push(doc.layer(a).unwrap(), p).unwrap();
        }
        b.finish(doc.layer(a).unwrap());
        assert!(b.tiles().is_empty() && !b.mask_tiles().is_empty());
        let preview = b.preview(a);
        let shown: Vec<Vec<u8>> = [(0, 0), (1, 0)]
            .iter()
            .map(|&k| doc.render_tile_rgba8(k, Some(&preview)))
            .collect();
        ed.apply(Command::Stroke {
            symmetry: None,
            layer: a,
            brush,
            points,
            target,
        })
        .unwrap();
        let after = ed.document();
        assert_eq!(shown[0], after.render_tile_rgba8((0, 0), None), "{tool:?}");
        assert_eq!(shown[1], after.render_tile_rgba8((1, 0), None), "{tool:?}");
    }
}

#[test]
fn filling_and_clearing_a_mask() {
    let (mut ed, a) = editor(300, 40);
    ed.apply(Command::AddMask {
        layer: a,
        init: MaskInit::RevealAll,
    })
    .unwrap();
    ed.apply(Command::SelectRect {
        x0: 0.0,
        y0: 0.0,
        x1: 100.5,
        y1: 40.0,
        combine: Combine::Replace,
    })
    .unwrap();
    roundtrip(&mut ed, fill(a, Color::BLACK, Target::Mask));
    assert_eq!(hidden(&ed, a, 50, 5), 1.0);
    assert_eq!(hidden(&ed, a, 100, 5), 0.5, "partly selected");
    assert_eq!(hidden(&ed, a, 200, 5), 0.0);
    ed.apply(Command::Deselect).unwrap();
    roundtrip(
        &mut ed,
        Command::Fill {
            layer: a,
            color: Color::WHITE,
            opacity: 0.5,
            target: Target::Mask,
        },
    );
    assert_eq!(hidden(&ed, a, 50, 5), 0.5);
    ed.apply(Command::SelectRect {
        x0: 0.0,
        y0: 0.0,
        x1: 20.0,
        y1: 40.0,
        combine: Combine::Replace,
    })
    .unwrap();
    roundtrip(
        &mut ed,
        Command::Clear {
            layer: a,
            target: Target::Mask,
        },
    );
    assert_eq!(hidden(&ed, a, 10, 5), 0.0);
    assert_eq!(hidden(&ed, a, 50, 5), 0.5);
    ed.apply(Command::Deselect).unwrap();
    roundtrip(
        &mut ed,
        Command::Clear {
            layer: a,
            target: Target::Mask,
        },
    );
    assert!(
        ed.document()
            .layer(a)
            .unwrap()
            .mask
            .as_ref()
            .unwrap()
            .hide
            .tiles
            .is_empty()
    );
}

/// A doc with a raster layer inside a folder, with pixels and a mask.
fn nested_with_mask() -> (Editor, LayerId, LayerId) {
    let (mut ed, a) = editor(300, 200);
    let f = added(ed.apply(add_folder(None, false)).unwrap());
    let inner = added(ed.apply(add_layer(Some(f), None)).unwrap());
    ed.apply(Command::SelectRect {
        x0: 10.0,
        y0: 20.0,
        x1: 40.0,
        y1: 50.0,
        combine: Combine::Replace,
    })
    .unwrap();
    ed.apply(fill(inner, Color([0, 0, 0]), Target::Pixels))
        .unwrap();
    ed.apply(fill(a, Color([0, 0, 255]), Target::Pixels))
        .unwrap();
    ed.apply(Command::AddMask {
        layer: inner,
        init: MaskInit::FromSelection,
    })
    .unwrap();
    ed.apply(Command::AddMask {
        layer: f,
        init: MaskInit::RevealAll,
    })
    .unwrap();
    ed.apply(Command::SelectRect {
        x0: 250.0,
        y0: 150.0,
        x1: 260.0,
        y1: 160.0,
        combine: Combine::Replace,
    })
    .unwrap();
    ed.apply(fill(f, Color::BLACK, Target::Mask)).unwrap();
    ed.apply(Command::Deselect).unwrap();
    (ed, f, inner)
}

#[test]
fn canvas_changes_reach_nested_layers_and_masks() {
    let (mut ed, f, inner) = nested_with_mask();
    assert_eq!(px(&ed, inner, 10, 20)[3], 1.0);
    assert_eq!(hidden(&ed, inner, 5, 5), 1.0);
    assert_eq!(hidden(&ed, inner, 15, 25), 0.0);
    roundtrip(&mut ed, Command::FlipCanvas { horizontal: true });
    assert_eq!(px(&ed, inner, 299 - 10, 20)[3], 1.0);
    assert_eq!(px(&ed, inner, 10, 20)[3], 0.0);
    assert_eq!(hidden(&ed, inner, 299 - 15, 25), 0.0);
    assert_eq!(hidden(&ed, f, 299 - 255, 155), 1.0);
    ed.undo().unwrap();
    roundtrip(&mut ed, Command::RotateCanvas90 { clockwise: true });
    // (x, y) → (h − 1 − y, x)
    assert_eq!(px(&ed, inner, 199 - 20, 10)[3], 1.0);
    assert_eq!(hidden(&ed, f, 199 - 155, 255), 1.0);
    ed.undo().unwrap();
    roundtrip(
        &mut ed,
        Command::ResizeCanvas {
            width: 200,
            height: 200,
            anchor: Anchor::TopLeft,
        },
    );
    assert!(
        ed.document()
            .layer(f)
            .unwrap()
            .mask
            .as_ref()
            .unwrap()
            .hide
            .tiles
            .is_empty(),
        "the folder mask fell off the canvas"
    );
    ed.undo().unwrap();
    roundtrip(
        &mut ed,
        Command::ResampleCanvas {
            width: 150,
            height: 100,
            mode: Mode::Nearest,
        },
    );
    assert_eq!(px(&ed, inner, 10, 15)[3], 1.0);
    assert_eq!(hidden(&ed, inner, 10, 15), 0.0);
    assert_eq!(hidden(&ed, inner, 100, 15), 1.0);
    assert_eq!(hidden(&ed, f, 127, 77), 1.0);
}

#[test]
fn masks_move_with_their_pixels() {
    let (mut ed, _f, inner) = nested_with_mask();
    roundtrip(
        &mut ed,
        Command::MovePixels {
            layer: inner,
            dx: 100,
            dy: 0,
        },
    );
    assert_eq!(px(&ed, inner, 110, 20)[3], 1.0);
    assert_eq!(hidden(&ed, inner, 115, 25), 0.0);
    assert_eq!(
        hidden(&ed, inner, 15, 25),
        0.0,
        "moved away: nothing hidden"
    );
    ed.undo().unwrap();
    roundtrip(
        &mut ed,
        Command::FlipLayer {
            layer: inner,
            horizontal: true,
        },
    );
    assert_eq!(hidden(&ed, inner, 299 - 15, 25), 0.0);
    assert_eq!(hidden(&ed, inner, 15, 25), 1.0);
    ed.undo().unwrap();
    roundtrip(
        &mut ed,
        Command::TransformLayer {
            layer: inner,
            matrix: Some([1.0, 0.0, 50.0, 0.0, 1.0, 10.0]),
            scale_x: None,
            scale_y: None,
            rotate_degrees: None,
            translate_x: None,
            translate_y: None,
            center: None,
            nodes: Vec::new(),
            keep_line_width: false,
            mode: Mode::Nearest,
        },
    );
    assert_eq!(px(&ed, inner, 60, 30)[3], 1.0);
    assert_eq!(hidden(&ed, inner, 65, 35), 0.0);
    // with a selection only the selected part of the mask moves
    ed.undo().unwrap();
    ed.apply(Command::SelectRect {
        x0: 0.0,
        y0: 0.0,
        x1: 25.0,
        y1: 200.0,
        combine: Combine::Replace,
    })
    .unwrap();
    roundtrip(
        &mut ed,
        Command::MovePixels {
            layer: inner,
            dx: 0,
            dy: 100,
        },
    );
    assert_eq!(hidden(&ed, inner, 15, 125), 0.0);
    assert_eq!(hidden(&ed, inner, 30, 25), 0.0, "not selected: stays");
    assert_eq!(hidden(&ed, inner, 30, 5), 1.0);
}

#[test]
fn mask_strokes_report_dirty_tiles() {
    let (mut ed, a) = editor(600, 300);
    ed.apply(Command::AddMask {
        layer: a,
        init: MaskInit::RevealAll,
    })
    .unwrap();
    ed.take_dirty();
    ed.apply(Command::Stroke {
        symmetry: None,
        layer: a,
        brush: BrushParams::default(),
        points: pts(&[(10.0, 10.0)]),
        target: Target::Mask,
    })
    .unwrap();
    assert_eq!(
        ed.take_dirty(),
        Dirty::Tiles(std::collections::HashSet::from([(0, 0)]))
    );
}

#[test]
fn new_commands_parse_from_json() {
    let parse = |s: &str| serde_json::from_str::<Command>(s).unwrap();
    assert_eq!(
        parse(r#"{"op":"add_folder","pass_through":true}"#),
        Command::AddFolder {
            name: None,
            above: None,
            parent: None,
            pass_through: true
        }
    );
    assert_eq!(
        parse(r#"{"op":"move_layer","layer":2,"parent":3,"index":0}"#),
        move_to(2, Some(3), 0)
    );
    assert_eq!(
        parse(r#"{"op":"add_mask","layer":1,"init":"from_selection"}"#),
        Command::AddMask {
            layer: 1,
            init: MaskInit::FromSelection
        }
    );
    assert_eq!(
        parse(r#"{"op":"clear","layer":1,"target":"mask"}"#),
        Command::Clear {
            layer: 1,
            target: Target::Mask
        }
    );
    assert_eq!(
        parse(r#"{"op":"group_layers","layers":[1,2]}"#),
        Command::GroupLayers {
            layers: vec![1, 2],
            name: None
        }
    );
    for s in [
        r#"{"op":"ungroup","folder":2}"#,
        r#"{"op":"merge_folder","folder":2}"#,
        r#"{"op":"delete_mask","layer":2}"#,
        r#"{"op":"apply_mask","layer":2}"#,
        r#"{"op":"invert_mask","layer":2}"#,
        r#"{"op":"set_mask_enabled","layer":2,"enabled":false}"#,
        r#"{"op":"set_layer","layer":2,"pass_through":true}"#,
        r##"{"op":"fill","layer":2,"color":"#000000","target":"mask"}"##,
        r#"{"op":"stroke","layer":2,"points":[{"x":1,"y":1}],"target":"pixels"}"#,
    ] {
        parse(s);
    }
}

/// Linework, shape, text and ruler layers (kept from a `.sai2` file) are
/// never changed in a way that would lose or misplace their content: sumi
/// refuses to paint on them, merge them away or move the canvas under
/// them, and undo brings a deleted one back whole.
#[test]
fn vector_layers_are_protected() {
    use crate::layer::{Foreign, RawBlock, VectorKind};
    let (mut ed, a) = editor(64, 64);
    let mut doc = ed.document().clone();
    let mut pen = Layer::new(50, "pen");
    pen.foreign = Some(Foreign {
        kind: VectorKind::Linework,
        tag: *b"liwk",
        blocks: vec![RawBlock {
            tag: *b"liwk",
            data: std::sync::Arc::from(&[1u8, 2, 3, 4][..]),
        }],
    });
    doc.layers.push(Layer::folder(51, "F", vec![pen]));
    ed = Editor::new(doc);
    let info = ed.document().layer_infos();
    let pen_info = info.iter().find(|i| i.id == 50).unwrap();
    assert_eq!(pen_info.kind, LayerKind::Vector);
    assert_eq!(pen_info.vector, Some(VectorKind::Linework));
    refused(
        &mut ed,
        fill(50, Color::BLACK, Target::Pixels),
        "cannot edit",
    );
    refused(
        &mut ed,
        Command::FlipCanvas { horizontal: true },
        "cannot flip the canvas",
    );
    refused(
        &mut ed,
        Command::MergeFolder { folder: 51 },
        "merging would lose",
    );
    // the one raster layer still cannot be deleted: the vector layer does
    // not count as something to paint on
    refused(&mut ed, Command::DeleteLayer { layer: a }, "");
    roundtrip(&mut ed, Command::DeleteLayer { layer: 50 });
    ed.undo().unwrap();
    assert!(ed.document().layer(50).unwrap().foreign.is_some());
}
