//! 羽化选区 (sumi's own): the selection's coverage blurred with a Gaussian.
use sumi_core::{Command, Document, Editor};

fn cmd(v: serde_json::Value) -> Command {
    serde_json::from_value(v).unwrap()
}

fn editor() -> Editor {
    Editor::new(Document::new(200, 160, None).unwrap())
}

fn total(ed: &Editor) -> f64 {
    let sel = ed.document().selection();
    (0..160)
        .flat_map(|y| (0..200).map(move |x| (x, y)))
        .map(|(x, y)| f64::from(sel.get(x, y)))
        .sum()
}

#[test]
fn feather_softens_the_edge_and_keeps_the_area() {
    let mut ed = editor();
    ed.apply(cmd(serde_json::json!({
        "op": "select_rect", "x0": 60, "y0": 50, "x1": 140, "y1": 110
    })))
    .unwrap();
    let before = total(&ed);
    ed.apply(cmd(
        serde_json::json!({"op": "feather_selection", "radius": 6}),
    ))
    .unwrap();
    let sel = ed.document().selection();
    // far inside it stays full, far outside it stays empty
    assert!(sel.get(100, 80) > 0.999, "{}", sel.get(100, 80));
    assert_eq!(sel.get(10, 10), 0.0);
    // the old edge is now half selected, and the fall-off is monotonic
    let across: Vec<f32> = (40..80).map(|x| sel.get(x, 80)).collect();
    assert!(
        (sel.get(59, 80) + sel.get(60, 80) - 1.0).abs() < 0.02,
        "{} {}",
        sel.get(59, 80),
        sel.get(60, 80)
    );
    assert!(across.windows(2).all(|w| w[0] <= w[1] + 1e-6), "{across:?}");
    assert!(sel.get(52, 80) > 0.0 && sel.get(52, 80) < 0.5);
    assert!(sel.get(68, 80) > 0.5 && sel.get(68, 80) < 1.0);
    // a blur moves coverage around, it does not add or remove any
    let after = total(&ed);
    assert!((after - before).abs() < before * 0.002, "{before} {after}");

    ed.undo().unwrap();
    let sel = ed.document().selection();
    assert_eq!((sel.get(59, 80), sel.get(60, 80)), (0.0, 1.0));
    ed.redo().unwrap();
    assert!((total(&ed) - after).abs() < 1e-6);
}

#[test]
fn feather_does_not_fade_at_the_canvas_edge() {
    let mut ed = editor();
    ed.apply(cmd(serde_json::json!({
        "op": "select_rect", "x0": 0, "y0": 0, "x1": 80, "y1": 160
    })))
    .unwrap();
    ed.apply(cmd(
        serde_json::json!({"op": "feather_selection", "radius": 10}),
    ))
    .unwrap();
    let sel = ed.document().selection();
    // the selection ran into three canvas edges: still full there
    for (x, y) in [(0, 0), (0, 80), (0, 159), (30, 0), (30, 159)] {
        assert!(sel.get(x, y) > 0.999, "({x},{y}) = {}", sel.get(x, y));
    }
    // its free edge is soft
    assert!((sel.get(79, 80) + sel.get(80, 80) - 1.0).abs() < 0.02);
    // nothing is selected outside the canvas
    assert_eq!(sel.get(-1, 80), 0.0);
    assert_eq!(sel.get(40, 160), 0.0);

    // everything selected stays everything selected
    let mut ed = editor();
    ed.apply(Command::SelectAll).unwrap();
    ed.apply(cmd(
        serde_json::json!({"op": "feather_selection", "radius": 25}),
    ))
    .unwrap();
    assert!((total(&ed) - 200.0 * 160.0).abs() < 1.0);
}

#[test]
fn feather_checks_its_input_and_works_for_large_radii() {
    let mut ed = editor();
    let feather = |r: f64| cmd(serde_json::json!({"op": "feather_selection", "radius": r}));
    assert!(ed.apply(feather(5.0)).is_err(), "nothing selected");
    ed.apply(cmd(serde_json::json!({
        "op": "select_ellipse", "x0": 70, "y0": 50, "x1": 130, "y1": 110
    })))
    .unwrap();
    for bad in [0.0, 0.05, 100.5, -3.0] {
        assert!(ed.apply(feather(bad)).is_err(), "{bad}");
    }
    let before = total(&ed);
    // above 3 px the blur switches to box passes: same conservation, as
    // long as the soft band stays on the canvas (what leaves it is cut off)
    ed.apply(feather(12.0)).unwrap();
    let after = total(&ed);
    assert!((after - before).abs() < before * 0.01, "{before} {after}");
    let sel = ed.document().selection();
    assert!(sel.get(100, 80) > sel.get(100, 40) && sel.get(100, 40) > 0.0);
}
