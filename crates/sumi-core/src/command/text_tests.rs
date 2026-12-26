use super::*;
use crate::Error;
use serde_json::json;

fn command(v: serde_json::Value) -> Command {
    serde_json::from_value(v).unwrap()
}
fn add(ed: &mut Editor) -> LayerId {
    let c = command(json!({"op":"add_text_layer", "x":20, "y":20, "text":"Hello"}));
    assert_eq!(c.label(), "add text");
    let Outcome::LayerAdded { layer } = ed.apply(c).unwrap() else {
        panic!()
    };
    layer
}

fn styled_runs() -> Vec<crate::text::TextRun> {
    [
        ("AAA", 24.0, Color::BLACK, false, false),
        ("BBB", 36.0, Color([255, 0, 0]), true, false),
        ("CCC", 24.0, Color([0, 0, 255]), false, true),
    ]
    .into_iter()
    .map(|(text, size, color, bold, italic)| crate::text::TextRun {
        text: text.into(),
        font: "Microsoft YaHei".into(),
        size,
        color,
        bold,
        italic,
    })
    .collect()
}

#[test]
fn replace_text_runs_preserves_styles_and_undo_redo() {
    let mut ed = Editor::new(Document::new(300, 100, None).unwrap());
    let id = add(&mut ed);
    let original = styled_runs();
    ed.apply(command(
        json!({"op":"set_text", "layer":id, "runs":original}),
    ))
    .unwrap();
    let before = ed.document().layer(id).unwrap().text.clone().unwrap();
    let mut changed = original.clone();
    changed[1].text = "B🙂中B".into();
    ed.apply(command(json!({"op":"set_text", "layer":id, "runs":changed,
        "vertical":true, "x":25, "y":30})))
        .unwrap();
    let after = ed.document().layer(id).unwrap().text.clone().unwrap();
    assert_eq!(after.runs, changed);
    assert_eq!(after.runs[0], original[0]);
    assert_eq!(after.runs[2], original[2]);
    assert!(after.vertical);
    assert_eq!(after.origin, [25.0, 30.0]);
    let pixels = ed.document().render_rgba8();
    ed.undo().unwrap();
    assert_eq!(
        ed.document().layer(id).unwrap().text.as_ref().unwrap(),
        &before
    );
    ed.redo().unwrap();
    assert_eq!(
        ed.document().layer(id).unwrap().text.as_ref().unwrap(),
        &after
    );
    assert_eq!(ed.document().render_rgba8(), pixels);
}

#[test]
fn text_runs_normalize_and_clear_like_legacy() {
    let mut ed = Editor::new(Document::new(300, 100, None).unwrap());
    let id = add(&mut ed);
    let runs = styled_runs();
    let mut empty = runs[2].clone();
    empty.text.clear();
    ed.apply(command(json!({"op":"set_text", "layer":id,
        "runs":[empty, runs[0], empty, runs[0], runs[1], runs[2], empty]})))
        .unwrap();
    let mut expected = runs.clone();
    expected[0].text = "AAAAAA".into();
    assert_eq!(
        ed.document().layer(id).unwrap().text.as_ref().unwrap().runs,
        expected
    );
    ed.apply(command(json!({"op":"set_text", "layer":id, "text":""})))
        .unwrap();
    let cleared = ed.document().layer(id).unwrap().text.clone().unwrap();
    ed.undo().unwrap();
    for empty_runs in [vec![], vec![empty]] {
        ed.apply(command(
            json!({"op":"set_text", "layer":id, "runs":empty_runs}),
        ))
        .unwrap();
        assert_eq!(
            ed.document().layer(id).unwrap().text.as_ref().unwrap(),
            &cleared
        );
        assert!(ed.document().layer(id).unwrap().tiles.is_empty());
        ed.undo().unwrap();
    }
}

#[test]
fn text_runs_reject_conflicts_and_limits_without_mutation() {
    let mut ed = Editor::new(Document::new(300, 100, None).unwrap());
    let id = add(&mut ed);
    let before = ed.document().layer(id).unwrap().text.clone();
    let state = ed.state_id();
    let runs = styled_runs();
    for (field, value) in [
        ("text", json!("x")),
        ("font", json!("Arial")),
        ("size", json!(20)),
        ("color", json!("#ff0000")),
        ("bold", json!(false)),
        ("italic", json!(false)),
    ] {
        let mut cmd = json!({"op":"set_text", "layer":id, "runs":runs});
        cmd[field] = value;
        assert!(
            matches!(ed.apply(command(cmd)), Err(Error::Invalid(message))
            if message.contains("either runs or"))
        );
    }
    let mut invalid = runs[0].clone();
    for size in [0.0, 1000.01, -1.0] {
        invalid.size = size;
        assert!(matches!(
            ed.apply(command(json!({"op":"set_text", "layer":id,
            "runs":[invalid]}))),
            Err(Error::Invalid(_))
        ));
    }
    invalid = runs[0].clone();
    invalid.text = "🙂".repeat(crate::text::MAX_CHARS + 1);
    for invalid_runs in [
        vec![invalid],
        vec![runs[0].clone(); crate::text::MAX_RUNS + 1],
    ] {
        assert!(matches!(
            ed.apply(command(json!({"op":"set_text", "layer":id,
            "runs":invalid_runs}))),
            Err(Error::Invalid(_))
        ));
    }
    assert_eq!(ed.state_id(), state);
    assert_eq!(ed.document().layer(id).unwrap().text, before);
    // Scalar count, not UTF-8 bytes; both inclusive limits are accepted.
    let mut boundary = runs[0].clone();
    boundary.text = "🙂".repeat(crate::text::MAX_CHARS);
    ed.apply(command(
        json!({"op":"set_text", "layer":id, "runs":[boundary],
        "x":10000}),
    ))
    .unwrap();
    let mut boundary = Vec::new();
    for i in 0..crate::text::MAX_RUNS {
        let mut run = runs[i % 2].clone();
        run.text = " ".into();
        boundary.push(run);
    }
    ed.apply(command(
        json!({"op":"set_text", "layer":id, "runs":boundary}),
    ))
    .unwrap();
}

#[test]
fn legacy_set_text_deserializes_and_still_flattens() {
    let mut ed = Editor::new(Document::new(300, 100, None).unwrap());
    let id = add(&mut ed);
    let runs = styled_runs();
    for patch in [
        json!({"text":"edited"}),
        json!({"font":"Arial"}),
        json!({"size":30}),
        json!({"color":"#123456"}),
        json!({"bold":true}),
        json!({"italic":true}),
        json!({"vertical":true}),
    ] {
        ed.apply(command(json!({"op":"set_text", "layer":id, "runs":runs})))
            .unwrap();
        let mut cmd = json!({"op":"set_text", "layer":id});
        cmd.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        let cmd = command(cmd);
        assert!(matches!(&cmd, Command::SetText { runs: None, .. }));
        assert!(serde_json::to_value(&cmd).unwrap().get("runs").is_none());
        ed.apply(cmd).unwrap();
        let t = ed.document().layer(id).unwrap().text.as_ref().unwrap();
        let mut expected = serde_json::to_value(&runs[0]).unwrap();
        expected["text"] = json!("AAABBBCCC");
        for (key, value) in patch.as_object().unwrap() {
            if key != "vertical" {
                expected[key] = value.clone();
            }
        }
        assert_eq!(
            t.runs,
            vec![serde_json::from_value::<crate::text::TextRun>(expected).unwrap()]
        );
    }
}

#[test]
fn text_add_edit_move_rasterize_undo_redo() {
    let mut ed = Editor::new(Document::new(600, 160, None).unwrap());
    let empty = ed.document().render_rgba8();
    let id = add(&mut ed);
    let first = ed.document().render_rgba8();
    assert_ne!(first, empty);
    let l = ed.document().layer(id).unwrap();
    assert_eq!(l.kind(), crate::LayerKind::Vector);
    assert_eq!(l.text.as_ref().unwrap().runs[0].font, "Microsoft YaHei");
    assert_eq!(l.text.as_ref().unwrap().runs[0].size, 24.0);
    let info = ed
        .document()
        .layer_infos()
        .into_iter()
        .find(|l| l.id == id)
        .unwrap();
    assert_eq!(info.vector, Some(crate::VectorKind::Text));
    assert_eq!(info.text.as_deref(), Some("Hello"));
    assert!(l.tiles.values().any(|t| !t.is_empty()));
    assert!((20..120).any(|x| (20..70).any(|y| l.pixel(x, y)[3] > 0.0)));
    ed.undo().unwrap();
    assert_eq!(ed.document().render_rgba8(), empty);
    ed.redo().unwrap();
    assert_eq!(ed.document().render_rgba8(), first);
    let edit = command(
        json!({"op":"set_text", "layer":id, "text":"World", "color":"#ff0000", "bold":true}),
    );
    assert_eq!(edit.label(), "edit text");
    ed.apply(edit).unwrap();
    let edited = ed.document().render_rgba8();
    assert_ne!(first, edited);
    ed.undo().unwrap();
    assert_eq!(ed.document().render_rgba8(), first);
    ed.redo().unwrap();
    assert_eq!(ed.document().render_rgba8(), edited);
    ed.apply(Command::MovePixels {
        layer: id,
        dx: 300,
        dy: 10,
    })
    .unwrap();
    let moved = ed.document().render_rgba8();
    let l = ed.document().layer(id).unwrap();
    assert_eq!(l.text.as_ref().unwrap().origin, [320.0, 30.0]);
    assert!(
        !l.tiles.contains_key(&(0, 0)),
        "old text tiles must be cleared"
    );
    ed.undo().unwrap();
    assert_eq!(ed.document().render_rgba8(), edited);
    ed.redo().unwrap();
    assert_eq!(ed.document().render_rgba8(), moved);
    ed.apply(Command::RasterizeLayer { layer: id }).unwrap();
    assert!(ed.document().layer(id).unwrap().is_raster());
    assert_eq!(ed.document().render_rgba8(), moved);
    ed.undo().unwrap();
    assert!(ed.document().layer(id).unwrap().text.is_some());
    ed.redo().unwrap();
    assert!(ed.document().layer(id).unwrap().text.is_none());
}

#[test]
fn text_refuses_paint_free_transforms_and_locked_edits() {
    let mut ed = Editor::new(Document::new(100, 100, None).unwrap());
    let id = add(&mut ed);
    let before = ed.document().render_rgba8();
    let stroke = Command::Stroke {
        layer: id,
        brush: BrushParams::default(),
        points: vec![StrokePoint {
            x: 30.,
            y: 30.,
            pressure: 1.,
            tip_angle: None,
        }],
        target: Target::Pixels,
        symmetry: None,
    };
    assert!(
        ed.apply(stroke)
            .unwrap_err()
            .to_string()
            .contains("text layer")
    );
    assert!(
        ed.apply(command(
            json!({"op":"transform_layer", "layer":id, "translate_x":2})
        ))
        .is_err()
    );
    assert_eq!(ed.document().render_rgba8(), before);
    ed.apply(command(
        json!({"op":"set_layer", "layer":id, "locks":{"paint":true}}),
    ))
    .unwrap();
    assert!(
        ed.apply(command(
            json!({"op":"set_text", "layer":id, "text":"locked"})
        ))
        .unwrap_err()
        .to_string()
        .contains("locked")
    );
}

#[test]
fn text_placement_preserves_runs_and_spill_preserves_content() {
    let mut ed = Editor::new(Document::new(200, 100, None).unwrap());
    let id = add(&mut ed);
    let mut t = (**ed.document().layer(id).unwrap().text.as_ref().unwrap()).clone();
    let mut run = t.runs[0].clone();
    run.text = " second".into();
    run.italic = true;
    t.runs.push(run);
    text::replace(&mut ed.doc, id, t.clone()).unwrap();
    ed.apply(command(json!({"op":"set_text", "layer":id, "x":30})))
        .unwrap();
    assert_eq!(
        ed.document().layer(id).unwrap().text.as_ref().unwrap().runs,
        t.runs
    );
    ed.apply(command(json!({"op":"set_text", "layer":id, "size":30})))
        .unwrap();
    assert_eq!(
        ed.document()
            .layer(id)
            .unwrap()
            .text
            .as_ref()
            .unwrap()
            .runs
            .len(),
        1
    );
    for original in [Some(Arc::new(t)), None] {
        let bytes = spill::encode(&Revert::Text {
            layer: id,
            text: original.clone(),
        })
        .unwrap();
        let Revert::Text { layer, text } = spill::decode(&bytes).unwrap() else {
            panic!()
        };
        assert_eq!(layer, id);
        assert_eq!(
            text.as_ref().map(|t| crate::text::to_bytes(t)),
            original.as_ref().map(|t| crate::text::to_bytes(t))
        );
    }
    ed.set_spill(Box::new(MemorySpill::default()), 0);
    let before = ed.document().render_rgba8();
    ed.apply(Command::DeleteLayer { layer: id }).unwrap();
    ed.apply(Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    })
    .unwrap();
    ed.undo().unwrap();
    ed.undo().unwrap();
    assert_eq!(ed.document().render_rgba8(), before);
    assert!(ed.document().layer(id).unwrap().text.is_some());
}

/// Rasterizing a layer with a paper keeps its look. The paper
/// shows on text, shape and pen layers as on raster ones; it used to
/// appear only once the layer was rasterized.
#[test]
fn paper_shows_on_object_layers_and_rasterizing_keeps_the_look() {
    let _guard = crate::texture::ROOT_TEST
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    crate::texture::use_builtin(true);
    crate::texture::set_roots(vec![]);
    let paper = |flag| crate::layer::PaperTexture {
        name: "图画纸".into(),
        strength: 100,
        scale: 100,
        flag,
    };
    let size = || Document::new(300, 160, Some(Color::WHITE)).unwrap();

    // text
    let mut ed = Editor::new(size());
    let id = add(&mut ed);
    check_rasterize(&mut ed, id, paper(0));

    // a pen line, without and with 应用到钢笔线
    for flag in [0, 1] {
        let mut ed = Editor::new(size());
        let Outcome::LayerAdded { layer } =
            ed.apply(command(json!({"op":"add_pen_layer"}))).unwrap()
        else {
            unreachable!()
        };
        ed.apply(Command::PenPath {
            symmetry: None,
            layer,
            nodes: vec![
                crate::linework::PenNode::at(30.0, 80.0),
                crate::linework::PenNode::at(250.0, 80.0),
            ],
            closed: false,
            style: crate::linework::PenStyle {
                size: 40.0,
                ..Default::default()
            },
            curve: Default::default(),
        })
        .unwrap();
        check_rasterize(&mut ed, layer, paper(flag));
    }
    crate::texture::use_builtin(false);
    crate::texture::set_roots(vec![]);
}

/// Give `layer` the paper, see that it shows, rasterize, see no change; then
/// undo both.
fn check_rasterize(ed: &mut Editor, layer: LayerId, paper: crate::layer::PaperTexture) {
    let plain = ed.document().render_rgba8();
    ed.apply(Command::SetPaper {
        layer,
        paper: Some(paper),
    })
    .unwrap();
    let papered = ed.document().render_rgba8();
    assert_ne!(plain, papered, "the paper shows");
    ed.apply(Command::RasterizeLayer { layer }).unwrap();
    assert!(ed.document().layer(layer).unwrap().is_raster());
    assert!(papered == ed.document().render_rgba8(), "the look stays");
    ed.undo().unwrap();
    assert!(papered == ed.document().render_rgba8());
    ed.undo().unwrap();
    assert!(plain == ed.document().render_rgba8());
}

fn text_layer(ed: &mut Editor, text: &str, size: f32) -> crate::Result<LayerId> {
    let cmd = serde_json::from_value(serde_json::json!({
        "op": "add_text_layer", "x": 10, "y": 10, "text": text, "size": size
    }))
    .unwrap();
    match ed.apply(cmd)? {
        Outcome::LayerAdded { layer } => Ok(layer),
        o => panic!("{o:?}"),
    }
}

/// Text the file reader would refuse is refused when it is made, also by
/// enlarging the picture; anything accepted reads back.
#[test]
fn accepted_text_can_be_read_back() {
    let mut ed = Editor::new(Document::new(64, 64, None).unwrap());
    assert!(text_layer(&mut ed, &"x".repeat(68), 1000.0).is_err());
    let layer = text_layer(&mut ed, &"x".repeat(67), 1000.0).unwrap();
    let text = ed.document().layer(layer).unwrap().text.clone().unwrap();
    assert!(crate::text::parse(&crate::text::to_bytes(&text)).is_some());
    ed.undo().unwrap();

    text_layer(&mut ed, &"x".repeat(1000), 200.0).unwrap();
    let before = ed.document().clone();
    let grow = Command::ResampleCanvas {
        width: 128,
        height: 128,
        mode: Default::default(),
    };
    assert!(ed.apply(grow).is_err());
    assert_eq!((ed.document().width, ed.document().height), (64, 64));
    assert_eq!(ed.document().render_rgba8(), before.render_rgba8());
}

#[test]
fn windows_line_breaks_are_one_line_break_and_names_are_one_line() {
    let mut ed = Editor::new(Document::new(64, 64, None).unwrap());
    let layer = text_layer(&mut ed, "\r\nHello\r\nWorld\r!", 12.0).unwrap();
    let l = ed.document().layer(layer).unwrap();
    assert_eq!(l.props.name, "Hello");
    assert_eq!(l.text.as_ref().unwrap().plain_text(), "\nHello\nWorld\n!");
}

/// A pen layer turns around its own lines: whatever is selected, and also
/// with a part off the canvas, four turns (or one and back) change nothing.
#[test]
fn turning_a_pen_layer_ignores_the_selection_and_the_canvas_edge() {
    let mut ed = Editor::new(Document::new(100, 100, None).unwrap());
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!()
    };
    ed.apply(Command::PenPath {
        symmetry: None,
        layer,
        nodes: vec![
            crate::linework::PenNode::at(60.0, 40.0),
            crate::linework::PenNode::at(140.0, 60.0),
        ],
        closed: false,
        style: Default::default(),
        curve: Default::default(),
    })
    .unwrap();
    let nodes = |ed: &Editor| {
        let w = ed
            .document()
            .layer(layer)
            .unwrap()
            .linework
            .clone()
            .unwrap();
        (w.shapes[0].paths[0].points.iter())
            .map(|p| p.point)
            .collect::<Vec<_>>()
    };
    let before = nodes(&ed);
    let turn = |clockwise| Command::RotateLayer90 { layer, clockwise };
    ed.apply(turn(true)).unwrap();
    let turned = nodes(&ed);
    ed.undo().unwrap();
    ed.apply(
        serde_json::from_value(serde_json::json!({
            "op": "select_rect", "x0": 0, "y0": 0, "x1": 10, "y1": 10
        }))
        .unwrap(),
    )
    .unwrap();
    ed.apply(turn(true)).unwrap();
    assert_eq!(nodes(&ed), turned, "the selection does not matter");
    ed.apply(turn(false)).unwrap();
    for (a, b) in nodes(&ed).iter().zip(&before) {
        assert!((a[0] - b[0]).abs() <= 1.0 && (a[1] - b[1]).abs() <= 1.0);
    }
}
