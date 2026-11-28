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
