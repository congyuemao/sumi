use serde_json::{Value, json};
use sumi_core::{Command, Document, Editor, FillMode, Outcome, ToolKind};

fn apply(ed: &mut Editor, value: Value) -> Outcome {
    ed.apply(serde_json::from_value(value).unwrap()).unwrap()
}

fn editor(w: u32, h: u32) -> (Editor, sumi_core::LayerId) {
    let ed = Editor::new(Document::new(w, h, None).unwrap());
    let id = ed.document().layers[0].id;
    (ed, id)
}

fn paste(
    ed: &mut Editor,
    w: u32,
    h: u32,
    pixel: impl Fn(u32, u32) -> [u8; 4],
) -> sumi_core::LayerId {
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgba.extend(pixel(x, y));
        }
    }
    let Outcome::LayerAdded { layer } = apply(
        ed,
        json!({"op":"paste_image","x":0,"y":0,"width":w,"height":h,"rgba":rgba}),
    ) else {
        panic!()
    };
    layer
}

fn stroke(layer: sumi_core::LayerId, target: &str, tool: &str, points: Value) -> Value {
    json!({"op":"stroke","layer":layer,"target":target,"points":points,
        "brush":{"tool":tool,"size":16,"hardness":1,"density":1,
        "size_by_pressure":false,"density_by_pressure":false,"color":"#00ff00"}})
}

#[test]
fn enclosed_ring_and_two_pixel_gap() {
    for gap in [0, 2] {
        let (mut ed, dest) = editor(40, 40);
        let ink = paste(&mut ed, 40, 40, |x, y| {
            let ring = (8..32).contains(&x)
                && (8..32).contains(&y)
                && (!(10..30).contains(&x) || !(10..30).contains(&y));
            let hole = gap == 2 && (19..21).contains(&x) && y < 10;
            if ring && !hole {
                [0, 0, 0, 255]
            } else {
                [0; 4]
            }
        });
        apply(
            &mut ed,
            json!({"op":"bucket_fill","layer":dest,"x":20,"y":20,"color":"#ff0000",
            "source":{"layer":ink},"mode":"enclosed","gap":gap}),
        );
        let l = ed.document().layer(dest).unwrap();
        for y in 0..40 {
            for x in 0..40 {
                if gap == 0 {
                    assert_eq!(
                        l.pixel(x, y)[3],
                        if (10..30).contains(&x) && (10..30).contains(&y) {
                            1.0
                        } else {
                            0.0
                        }
                    );
                } else if !(8..32).contains(&x) || !(8..32).contains(&y) {
                    assert_eq!(l.pixel(x, y)[3], 0.0, "gap leaked at {x},{y}");
                }
            }
        }
        assert_eq!(l.pixel(20, 20)[3], 1.0);
        assert_eq!(l.pixel(8, 20)[3], 0.0);
        ed.undo().unwrap();
        assert!(ed.document().layer(dest).unwrap().tiles.is_empty());
    }
}

#[test]
fn enclosed_uses_alpha_and_opaque_seed_falls_back() {
    let (mut ed, _) = editor(4, 1);
    let id = paste(&mut ed, 4, 1, |x, _| match x {
        0 => [0, 0, 0, 0],
        1 => [255, 0, 0, 30],
        2 => [0, 255, 0, 31],
        _ => [0, 0, 0, 255],
    });
    apply(
        &mut ed,
        json!({"op":"select_wand","source":{"layer":id},"x":0,"y":0,"mode":"enclosed","tolerance":30}),
    );
    assert_eq!(ed.document().selection().get(1, 0), 1.0);
    assert_eq!(ed.document().selection().get(2, 0), 0.0);
    apply(
        &mut ed,
        json!({"op":"select_wand","source":{"layer":id},"x":3,"y":0,"mode":"enclosed"}),
    );
    assert_eq!(ed.document().selection().get(3, 0), 1.0);
    assert_eq!(ed.document().selection().get(0, 0), 0.0);
}

#[test]
fn enclosed_zero_tolerance_blocks_even_the_faintest_nonzero_line() {
    let (mut ed, id) = editor(3, 1);
    apply(
        &mut ed,
        json!({"op":"select_rect","x0":1,"y0":0,"x1":2,"y1":1}),
    );
    apply(
        &mut ed,
        json!({"op":"fill","layer":id,"color":"#000000","opacity":1.0/32768.0}),
    );
    apply(&mut ed, json!({"op":"deselect"}));
    assert!(ed.document().layer(id).unwrap().pixel(1, 0)[3] > 0.0);
    apply(
        &mut ed,
        json!({"op":"select_wand","source":{"layer":id},"x":0,"y":0,"mode":"enclosed"}),
    );
    assert_eq!(ed.document().selection().get(0, 0), 1.0);
    assert_eq!(ed.document().selection().get(1, 0), 0.0);
    assert_eq!(ed.document().selection().get(2, 0), 0.0);
}

#[test]
fn all_similar_selects_disconnected_blobs_ignores_gap_and_expands() {
    let (mut ed, _) = editor(12, 3);
    let id = paste(&mut ed, 12, 3, |x, y| {
        if y == 1 && (x == 2 || x == 9) {
            [255, 0, 0, 255]
        } else {
            [0; 4]
        }
    });
    let command =
        json!({"op":"select_wand","source":{"layer":id},"x":2,"y":1,"mode":"all_similar","gap":20});
    apply(&mut ed, command.clone());
    assert_eq!(ed.document().selection().get(9, 1), 1.0);
    assert_eq!(ed.document().selection().get(8, 1), 0.0);
    let mut expanded = command;
    expanded["expand"] = json!(1);
    apply(&mut ed, expanded);
    assert_eq!(ed.document().selection().get(8, 1), 1.0);
    assert_eq!(ed.document().selection().get(5, 1), 0.0);
}

#[test]
fn old_json_defaults_to_connected() {
    let (mut ed, _) = editor(4, 1);
    let id = paste(&mut ed, 4, 1, |x, _| {
        if x == 0 || x == 3 {
            [255, 0, 0, 255]
        } else {
            [0; 4]
        }
    });
    let cmd: Command =
        serde_json::from_value(json!({"op":"select_wand","source":{"layer":id},"x":0,"y":0}))
            .unwrap();
    assert!(matches!(
        cmd,
        Command::SelectWand {
            mode: FillMode::Connected,
            ..
        }
    ));
    ed.apply(cmd).unwrap();
    assert_eq!(ed.document().selection().get(3, 0), 0.0);
    let cmd: Command = serde_json::from_value(
        json!({"op":"bucket_fill","layer":id,"x":0,"y":0,"color":"#000000"}),
    )
    .unwrap();
    assert!(matches!(
        cmd,
        Command::BucketFill {
            mode: FillMode::Connected,
            ..
        }
    ));
}

#[test]
fn marked_respects_compositing_and_ignores_unmarked_and_hidden_layers() {
    let (mut ed, base) = editor(8, 8);
    assert!(ed.document().marked_tiles().is_empty());
    apply(&mut ed, json!({"op":"fill","layer":base,"color":"#ff0000"}));
    apply(
        &mut ed,
        json!({"op":"set_layer","layer":base,"selection_source":true,"opacity":0.7}),
    );
    let top = paste(&mut ed, 8, 8, |_, _| [0, 0, 255, 180]);
    apply(
        &mut ed,
        json!({"op":"set_layer","layer":top,"selection_source":true,"clipping":true,"blend":"multiply"}),
    );
    apply(
        &mut ed,
        json!({"op":"add_mask","layer":top,"init":"reveal_all"}),
    );
    apply(
        &mut ed,
        json!({"op":"fill","layer":top,"target":"mask","color":"#888888"}),
    );
    let Outcome::LayerAdded { layer: folder } =
        apply(&mut ed, json!({"op":"group_layers","layers":[base,top]}))
    else {
        panic!()
    };
    apply(
        &mut ed,
        json!({"op":"set_layer","layer":folder,"opacity":0.6}),
    );
    let expected = ed.document().flattened_tiles();
    let other = paste(&mut ed, 8, 8, |_, _| [0, 255, 0, 255]);
    assert_eq!(ed.document().marked_tiles(), expected);
    apply(
        &mut ed,
        json!({"op":"set_layer","layer":other,"selection_source":true,"visible":false}),
    );
    assert_eq!(ed.document().marked_tiles(), expected);
    apply(
        &mut ed,
        json!({"op":"select_wand","source":"marked","mode":"enclosed","x":0,"y":0}),
    );
    assert_eq!(ed.document().selection().get(7, 7), 1.0);
    apply(
        &mut ed,
        json!({"op":"set_layer","layer":folder,"visible":false}),
    );
    assert!(ed.document().marked_tiles().is_empty());
}

#[test]
fn selection_strokes_ignore_layer_color_mixing_and_locks_and_undo() {
    let (mut ed, id) = editor(48, 32);
    apply(
        &mut ed,
        json!({"op":"set_layer","layer":id,"locks":{"all":true}}),
    );
    let points = json!([{"x":8,"y":16},{"x":36,"y":16}]);
    let cmd = stroke(99999, "selection", "watercolor", points.clone());
    assert!(
        serde_json::from_value::<Command>(cmd.clone())
            .unwrap()
            .is_selection()
    );
    apply(&mut ed, cmd);
    let painted = ed.document().selection().clone();
    assert!(painted.get(22, 16) > 0.9);
    assert_eq!(painted.get(0, 0), 0.0);
    assert!(ed.take_selection_dirty());
    apply(&mut ed, stroke(id, "selection", "eraser", points));
    assert!(ed.document().selection().get(22, 16) < painted.get(22, 16) * 0.1);
    ed.undo().unwrap();
    assert_eq!(ed.document().selection(), &painted);
    ed.undo().unwrap();
    assert!(ed.document().selection().tiles.is_empty());
    ed.redo().unwrap();
    apply(&mut ed, json!({"op":"set_layer","layer":id,"locks":{}}));
    apply(&mut ed, json!({"op":"fill","layer":id,"color":"#ff0000"}));
    assert_eq!(ed.document().layer(id).unwrap().pixel(0, 0), [0.0; 4]);
    assert!(ed.document().layer(id).unwrap().pixel(22, 16)[3] > 0.9);
    for tile in ed.document().selection().tiles.values() {
        assert!(tile.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(tile.iter().any(|&v| v > 0.0));
    }
    for op in ["fill", "clear"] {
        let mut cmd = json!({"op":op,"layer":99999,"target":"selection"});
        if op == "fill" {
            cmd["color"] = json!("#000000");
        }
        let err = ed.apply(serde_json::from_value(cmd).unwrap()).unwrap_err();
        assert!(err.to_string().contains("selection"));
    }
}

#[test]
fn selection_pressure_density_and_empty_tile_pruning() {
    let (mut ed, _) = editor(32, 32);
    let mut cmd = stroke(
        0,
        "selection",
        "brush",
        json!([{"x":10,"y":16,"pressure":0.25},{"x":24,"y":16,"pressure":0.25}]),
    );
    cmd["brush"]["density_by_pressure"] = json!(true);
    apply(&mut ed, cmd);
    let value = ed.document().selection().get(16, 16);
    assert!(value > 0.0 && value <= 0.25);
    apply(&mut ed, json!({"op":"deselect"}));
    let mut cmd = stroke(0, "selection", "eraser", json!([{"x":16,"y":16}]));
    apply(&mut ed, cmd.clone());
    assert!(ed.document().selection().tiles.is_empty());
    cmd["points"] = json!([]);
    assert!(ed.apply(serde_json::from_value(cmd).unwrap()).is_err());
}

#[test]
fn blur_softens_edge_preserves_alpha_and_undo() {
    let (mut ed, _) = editor(64, 48);
    let id = paste(&mut ed, 64, 48, |x, _| {
        if x < 32 { [255, 0, 0, 255] } else { [0; 4] }
    });
    let before = ed.document().layer(id).unwrap().tiles.clone();
    apply(
        &mut ed,
        stroke(id, "pixels", "blur", json!([{"x":32,"y":24}])),
    );
    let l = ed.document().layer(id).unwrap();
    assert!(l.pixel(31, 24)[3] < 1.0);
    assert!(l.pixel(32, 24)[3] > 0.0);
    let mut alpha = 0.0;
    for y in 0..48 {
        for x in 0..64 {
            let p = l.pixel(x, y);
            alpha += p[3];
            assert_eq!(p[1], 0.0, "green brush color leaked");
            assert_eq!(p[0], p[3], "premultiplied red remains red");
        }
    }
    assert!((alpha - 32.0 * 48.0).abs() < 0.1);
    ed.undo().unwrap();
    assert_eq!(ed.document().layer(id).unwrap().tiles, before);
}

#[test]
fn smudge_drags_color_forward_without_brush_color_and_undo() {
    let (mut ed, _) = editor(64, 32);
    let id = paste(&mut ed, 64, 32, |x, _| {
        if x < 24 { [255, 0, 0, 255] } else { [0; 4] }
    });
    let before = ed.document().layer(id).unwrap().tiles.clone();
    apply(
        &mut ed,
        stroke(
            id,
            "pixels",
            "smudge",
            json!([{"x":18,"y":16},{"x":44,"y":16}]),
        ),
    );
    let l = ed.document().layer(id).unwrap();
    assert!(
        l.pixel(32, 16)[3] > 0.05,
        "paint must be dragged into empty area"
    );
    assert_eq!(l.pixel(55, 16), [0.0; 4]);
    for tile in l.tiles.values() {
        assert!(tile.raw().iter().all(|p| p[1] == 0 && p[2] == 0));
    }
    ed.undo().unwrap();
    assert_eq!(ed.document().layer(id).unwrap().tiles, before);
}

#[test]
fn effects_respect_selection_pressure_and_locks_and_refuse_masks() {
    for tool in ["blur", "smudge"] {
        let (mut ed, _) = editor(40, 24);
        let id = paste(&mut ed, 40, 24, |x, _| {
            if x < 20 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 128]
            }
        });
        let before = ed.document().layer(id).unwrap().tiles.clone();
        let mut cmd = stroke(
            id,
            "pixels",
            tool,
            json!([{"x":16,"y":12,"pressure":0},{"x":28,"y":12,"pressure":0}]),
        );
        cmd["brush"]["density_by_pressure"] = json!(true);
        apply(&mut ed, cmd);
        assert_eq!(ed.document().layer(id).unwrap().tiles, before);
        apply(
            &mut ed,
            json!({"op":"select_rect","x0":18,"y0":8,"x1":26,"y1":16}),
        );
        apply(
            &mut ed,
            json!({"op":"set_layer","layer":id,"locks":{"alpha":true}}),
        );
        let cmd = stroke(id, "pixels", tool, json!([{"x":16,"y":12},{"x":28,"y":12}]));
        apply(&mut ed, cmd.clone());
        let l = ed.document().layer(id).unwrap();
        assert_eq!(
            l.pixel(27, 12),
            sumi_core::selection::pixel(&before, 27, 12)
        );
        for x in 0..40 {
            assert_eq!(
                l.pixel(x, 12)[3],
                sumi_core::selection::pixel(&before, x, 12)[3]
            );
        }
        assert_ne!(l.tiles, before, "effect should change selected colors");
        apply(
            &mut ed,
            json!({"op":"set_layer","layer":id,"locks":{"paint":true}}),
        );
        assert!(
            ed.apply(serde_json::from_value(cmd.clone()).unwrap())
                .is_err()
        );
        apply(&mut ed, json!({"op":"add_mask","layer":id}));
        let mut mask = cmd;
        mask["target"] = json!("mask");
        let err = ed.apply(serde_json::from_value(mask).unwrap()).unwrap_err();
        assert!(err.to_string().contains("do not support target mask"));
    }
}

#[test]
fn effect_presets_and_incremental_preview_match_commands() {
    assert_eq!(ToolKind::ALL.len(), 13);
    assert_eq!(
        (
            ToolKind::Blur.preset().size,
            ToolKind::Blur.preset().density
        ),
        (50.0, 1.0)
    );
    assert_eq!(
        (
            ToolKind::Smudge.preset().size,
            ToolKind::Smudge.preset().density
        ),
        (50.0, 0.9)
    );
    for tool in ["blur", "smudge"] {
        let (mut ed, _) = editor(280, 32);
        let id = paste(&mut ed, 280, 32, |x, _| {
            if x < 256 { [255, 0, 0, 255] } else { [0; 4] }
        });
        let cmd: Command = serde_json::from_value(stroke(
            id,
            "pixels",
            tool,
            json!([{"x":250,"y":16},{"x":265,"y":16}]),
        ))
        .unwrap();
        let Command::Stroke {
            ref brush,
            ref points,
            ..
        } = cmd
        else {
            panic!()
        };
        let mut builder =
            sumi_core::StrokeBuilder::for_document(brush.clone(), ed.document()).unwrap();
        for &p in points {
            builder.push(ed.document().layer(id).unwrap(), p).unwrap();
        }
        builder.finish(ed.document().layer(id).unwrap());
        let preview = builder.into_tiles();
        ed.apply(cmd).unwrap();
        for (key, tile) in preview {
            assert_eq!(&ed.document().layer(id).unwrap().tiles[&key], &tile);
        }
        assert!(ed.document().layer(id).unwrap().pixel(256, 16)[3] > 0.0);
    }
}
