//! One small test per defect the fault injection found in the command
//! layer. `FM-..` numbers are the findings of the fault report, `A-..`
//! those of the independent audit of the same week.

mod fault_support;

use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;
use std::time::Duration;

use fault_support::*;
use serde_json::{Value, json};
use sumi_core::command::RecordedEdit;
use sumi_core::{Command, Document, Editor, Outcome, StrokeBuilder, StrokePoint, Target, ToolKind};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Apply `v` to a menagerie on another thread; panics when it does not come
/// back (each takes well under two seconds on an idle machine, the rest is
/// room for a busy one) or runs into the memory ceiling (both used to be possible
/// with one short request). The error text, or `None` when it was applied.
fn apply(v: Value) -> Option<String> {
    let (tx, rx) = mpsc::channel();
    let shown = v.to_string();
    std::thread::spawn(move || {
        let (mut ed, _) = menagerie(64, 64);
        let before = whole_state(&ed);
        let got = ed.apply(cmd(v)).err().map(|e| e.to_string());
        if got.is_some() {
            assert_eq!(
                whole_state(&ed),
                before,
                "a refused command changed something"
            );
        }
        check_invariants(ed.document()).unwrap();
        let _ = tx.send(got);
    });
    rx.recv_timeout(Duration::from_secs(90))
        .unwrap_or_else(|e| panic!("{e}, memory ceiling {}: {shown}", OVER.load(Relaxed)))
}

fn ids() -> Ids {
    menagerie(64, 64).1
}

/// FM-01, A-15: `i32::MIN.abs()` is still negative, so it passed the limit.
#[test]
fn the_most_negative_move_is_refused() {
    let ids = ids();
    for layer in [ids.raster, ids.pen, ids.text] {
        for (dx, dy) in [(i32::MIN, 0), (0, i32::MIN), (400_001, 0)] {
            let got = apply(json!({"op":"move_pixels","layer":layer,"dx":dx,"dy":dy}));
            assert!(
                got.is_some_and(|e| e.contains("dx and dy")),
                "{layer} {dx} {dy}"
            );
        }
    }
}

/// FM-02: the walk to the next point adds a step to an `f32` distance. Past
/// 2^20 px the smallest step no longer changes it and the loop never ended;
/// somewhat shorter ways took minutes.
#[test]
fn strokes_to_far_away_points_are_refused() {
    let layer = ids().raster;
    for far in [1e7, -3e8, 3e19, 3e38] {
        for target in ["pixels", "selection"] {
            let got = apply(json!({"op":"stroke","layer":layer,"target":target,
                "points":[{"x":0,"y":0},{"x":far,"y":1}]}));
            assert!(got.is_some_and(|e| e.contains("too long")), "{far}");
        }
    }
    // leaving the canvas by a wide margin stays allowed
    assert_eq!(
        apply(json!({"op":"stroke","layer":layer,"brush":{"size":40},
            "points":[{"x":-20000,"y":0},{"x":30000,"y":60}]})),
        None
    );
}

/// FM-03: a figure 20 million pixels wide listed every tile of its box,
/// six billion of them, before throwing away those outside the canvas.
#[test]
fn huge_figures_and_lines_only_cost_their_canvas_part() {
    let ids = ids();
    for v in [
        json!({"op":"add_figure","layer":ids.shape,"rect":[-1e7,-1e7,1e7,1e7]}),
        json!({"op":"edit_pen_geometry","layer":ids.pen,"edit":
            {"operation":"transform","nodes":[{"path":ids.path,"node":0},{"path":ids.path,"node":1}],
             "matrix":[2e4,0,0,0,2e4,0]}}),
    ] {
        assert_eq!(apply(v), None);
    }
}

/// FM-04: a pen stroke skipped the coordinate limit of every other path.
#[test]
fn pen_strokes_have_the_coordinate_limit_of_pen_paths() {
    let ids = ids();
    for far in [1.1e7, 1e30] {
        let got = apply(json!({"op":"pen_stroke","layer":ids.pen,
            "points":[{"x":0,"y":0},{"x":far,"y":3},{"x":5,"y":9}]}));
        assert!(got.is_some_and(|e| e.contains("10000000")), "{far}");
    }
}

/// A-18: one perspective grid is active at a time, also after a copy.
#[test]
fn a_duplicated_grid_is_the_only_active_one() {
    let (mut ed, ids) = menagerie(64, 64);
    let before = snapshot(ed.document());
    ed.apply(cmd(json!({"op":"duplicate_layer","layer":ids.grid})))
        .unwrap();
    check_invariants(ed.document()).unwrap();
    ed.undo().unwrap();
    assert_eq!(snapshot(ed.document()), before);
    let data = ed.document().layer_data(ids.grid).unwrap();
    ed.apply(Command::InsertLayerData { above: None, data })
        .unwrap();
    check_invariants(ed.document()).unwrap();
}

/// A-16: a prepared stroke belongs to the command it was painted for.
#[test]
fn a_prepared_stroke_is_not_used_for_another_command() {
    let doc = Document::new(128, 64, None).unwrap();
    let layer = doc.layers[0].id;
    let mut ed = Editor::new(doc.clone());
    let brush = ToolKind::Brush.preset();
    let stroke = |x| Command::Stroke {
        layer,
        brush: brush.clone(),
        points: vec![StrokePoint {
            x,
            y: 32.0,
            pressure: 1.0,
            tip_angle: None,
        }],
        target: Target::Pixels,
        symmetry: None,
    };
    let start = ed.stroke_start();
    let mut b = StrokeBuilder::for_target(brush.clone(), ed.document(), Target::Pixels).unwrap();
    let Command::Stroke { points, .. } = stroke(20.0) else {
        unreachable!()
    };
    b.push(ed.document().layer(layer).unwrap(), points[0])
        .unwrap();
    let prepared = ed.prepare_live_stroke(&stroke(20.0), start, b).unwrap();
    ed.apply_prepared(stroke(100.0), prepared).unwrap();
    let mut replay = Editor::new(doc);
    replay.apply(stroke(100.0)).unwrap();
    assert_eq!(snapshot(ed.document()), snapshot(replay.document()));
}

/// A-25: the journal holds the name a new layer got, not "whatever the
/// language at replay calls it".
#[test]
fn generated_layer_names_are_recorded() {
    let (mut ed, ids) = menagerie(64, 64);
    for v in [
        json!({"op":"add_layer"}),
        json!({"op":"add_folder"}),
        json!({"op":"group_layers","layers":[ids.raster]}),
        json!({"op":"add_pen_layer"}),
        json!({"op":"add_shape_layer"}),
        json!({"op":"add_text_layer","x":1,"y":2,"text":""}),
        json!({"op":"add_text_layer","x":1,"y":2,"text":"Hello"}),
        json!({"op":"add_grid_layer","points":2}),
        json!({"op":"add_perspective_ruler_layer","name":null,"above":null,"parent":null,"points":2,"ruler":null}),
        json!({"op":"add_symmetry_ruler_layer","name":null,"above":null,"parent":null,"ruler":null}),
        json!({"op":"paste_image","x":0,"y":0,"width":1,"height":1,"rgba":[1,2,3,255]}),
    ] {
        ed.start_recording();
        let Ok(Outcome::LayerAdded { layer }) = ed.apply(cmd(v.clone())) else {
            panic!("{v}")
        };
        let name = ed.document().layer(layer).unwrap().props.name.clone();
        let [RecordedEdit::Apply { cmd: recorded, .. }] = &ed.take_recording()[..] else {
            panic!("{v}")
        };
        assert_eq!(serde_json::to_value(recorded).unwrap()["name"], json!(name));
    }
}

/// A batch that fails while it is being stopped is still rolled back.
#[test]
fn a_stop_during_the_failing_command_does_not_skip_the_rollback() {
    use std::sync::{Arc, atomic::AtomicBool};
    let (mut ed, ids) = menagerie(64, 64);
    let before = whole_state(&ed);
    let stop = Arc::new(AtomicBool::new(false));
    ed.set_execution(Some(sumi_core::command::Execution::new(
        stop.clone(),
        |_, _, _| {},
    )));
    let r = ed.apply_batch_with(
        vec![
            cmd(json!({"op":"fill","layer":ids.raster,"color":"#010203"})),
            cmd(json!({"op":"delete_layer","layer":9999})),
        ],
        "batch",
        true,
        true,
        |_, c| stop.store(matches!(c, Command::DeleteLayer { .. }), Relaxed),
    );
    assert!(r.cancelled && r.failed.is_some());
    assert!(r.rolled_back);
    assert_eq!(whole_state(&ed), before);
}

/// UC-01: after a caught panic the open batch must not swallow later edits.
#[test]
fn a_panic_in_a_batch_does_not_glue_later_edits_together() {
    let (mut ed, ids) = menagerie(64, 64);
    let fill = |c: &str| cmd(json!({"op":"fill","layer":ids.raster,"color":c}));
    let broken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ed.apply_batch_with(
            vec![fill("#010101"), fill("#020202")],
            "batch",
            true,
            true,
            |_, c| {
                assert!(*c != fill("#020202"), "injected");
            },
        )
    }));
    assert!(broken.is_err());
    ed.recover_from_panic();
    ed.apply(fill("#030303")).unwrap();
    let a = ed.undo_step().unwrap().batch;
    ed.apply(fill("#040404")).unwrap();
    assert_ne!(ed.undo_step().unwrap().batch, a);
}

/// A-48: a step that cannot be read back ends a batch undo in the middle.
/// The steps already undone are reported, with the reason.
#[test]
fn a_batch_undo_that_breaks_off_says_what_it_did() {
    struct NoReading;
    impl sumi_core::SpillStore for NoReading {
        fn put(&mut self, _: Vec<u8>) -> std::io::Result<u64> {
            Ok(1)
        }
        fn get(&mut self, _: u64) -> std::io::Result<Vec<u8>> {
            Err(std::io::Error::other("injected read failure"))
        }
    }
    let mut ed = Editor::new(Document::new(8, 8, None).unwrap());
    let layer = ed.document().layers[0].id;
    let fill = |c: &str| cmd(json!({"op":"fill","layer":layer,"color":c}));
    ed.set_spill(Box::new(NoReading), 0);
    ed.apply(fill("#010101")).unwrap();
    ed.apply_group([fill("#020202"), fill("#030303")], "batch", false);
    ed.wait_for_spill();
    let scope = sumi_core::command::HistoryScope::Batch;
    assert_eq!(ed.move_history(false, scope, false).unwrap().len(), 1);
    assert!(ed.take_history_error().unwrap().contains("injected"));
    // nothing could be undone now: a plain error, and nothing changes
    let before = ed.state_id();
    assert!(ed.move_history(false, scope, false).is_err());
    assert_eq!(ed.state_id(), before);
}

/// A-46: a replayed single edit is named after itself, as it was when made.
#[test]
fn a_replayed_single_edit_keeps_its_name() {
    use sumi_core::command::Author;
    let mut ed = Editor::new(Document::new(8, 8, None).unwrap());
    let add = || cmd(json!({"op":"add_layer"}));
    ed.apply_tagged(add(), None, Author::User, 1).unwrap();
    assert_eq!(ed.undo_step().unwrap().batch_label, "add layer");
    ed.begin_history_batch();
    ed.apply_tagged(add(), None, Author::Agent, 2).unwrap();
    ed.end_history_batch();
    assert_eq!(ed.undo_step().unwrap().batch_label, "apply_commands");
}

/// FM-20: a transform that keeps the size but sends the pixels beyond `i32`
/// never came back.
#[test]
fn transforms_to_far_away_places_are_refused() {
    let ids = ids();
    for layer in [ids.raster, ids.pen] {
        for v in [1e9, -1e10, 3e38, 1e300] {
            for t in [
                json!({"op":"transform_layer","layer":layer,"translate_x":v}),
                json!({"op":"transform_layer","layer":layer,"scale_x":2,"center":[v,-v]}),
                json!({"op":"transform_layer","layer":layer,"matrix":[1,0,v,0,1,-v]}),
            ] {
                assert!(apply(t).is_some_and(|e| e.contains("transform")), "{v}");
            }
        }
    }
    let far = json!({"op":"warp_layer","layer":ids.raster,
        "corners":[[1e9,0],[1000000040.0,0],[1000000040.0,40],[1e9,40]]});
    assert!(apply(far).is_some());
}

/// FM-22: only the `runs` form of `set_text` had the length limit the file
/// reader insists on. Longer text could be saved but not opened again.
#[test]
fn text_has_one_length_limit() {
    let ids = ids();
    let long = "a".repeat(65_537);
    for v in [
        json!({"op":"add_text_layer","x":1,"y":2,"text":long,"font":"Arial"}),
        json!({"op":"set_text","layer":ids.text,"text":long}),
        json!({"op":"set_text","layer":ids.text,"runs":[
            {"text":long,"font":"Arial","size":10,"color":"#000000"}]}),
    ] {
        assert!(apply(v).is_some_and(|e| e.contains("at most 65536")));
    }
}

/// A grid far larger than the layer, squeezed into a few pixels, passed both
/// size checks and then asked for memory for every pixel under the grid. A
/// failed request of that kind ends the program.
#[test]
fn a_grid_warp_over_a_huge_area_is_refused() {
    let ids = ids();
    for side in [40_000, 1_000_000] {
        let got = apply(json!({"op":"grid_warp_layer","layer":ids.raster,"grid":{
            "src":[0,0,side,side],"cols":1,"rows":1,
            "points":[[0,0],[10,0],[0,10],[10,10]],"kind":"lattice","blend":false}}));
        assert!(got.is_some_and(|e| e.contains("larger than")), "{side}");
    }
}

/// Lines are drawn anew after a transform, whatever area they span. The limit
/// for pixels kept large drawings from being moved.
#[test]
fn lines_across_a_large_canvas_can_be_transformed() {
    let mut doc = Document::new(10_000, 10_000, None).unwrap();
    doc.layers.clear();
    let mut ed = Editor::new(doc);
    let Outcome::LayerAdded { layer } = ed.apply(cmd(json!({"op":"add_pen_layer"}))).unwrap()
    else {
        panic!()
    };
    ed.apply(cmd(json!({"op":"pen_path","layer":layer,"closed":false,
        "nodes":[{"x":10,"y":10},{"x":9990,"y":9990}],"style":{"size":3}})))
        .unwrap();
    ed.apply(cmd(
        json!({"op":"transform_layer","layer":layer,"translate_x":5}),
    ))
    .unwrap();
}

/// The stricter lock rules hold for new edits only: recordings from before
/// contain such commands, and replaying has to give what they gave.
#[test]
fn strict_locks_protect_from_new_edits_and_leave_replays_alone() {
    let (ed, ids) = menagerie(64, 64);
    let doc = ed.document().clone();
    let layer = ids.raster;
    let paint = json!({"op":"set_layer","layer":layer,"locks":{"paint":true}});
    let all = json!({"op":"set_layer","layer":layer,"locks":{"all":true}});
    let alpha = json!({"op":"set_layer","layer":layer,"locks":{"alpha":true}});
    for (lock, edit) in [
        (
            &paint,
            json!({"op":"transform_layer","layer":layer,"scale_x":0.5}),
        ),
        (&all, json!({"op":"delete_layer","layer":layer})),
        (&alpha, json!({"op":"luminance_to_opacity","layer":layer})),
    ] {
        for strict in [false, true] {
            let mut ed = Editor::new(doc.clone());
            ed.strict_locks = strict;
            ed.apply(cmd(lock.clone())).unwrap();
            let before = whole_state(&ed);
            let got = ed.apply(cmd(edit.clone()));
            assert_eq!(got.is_err(), strict, "{edit}: {got:?}");
            assert_eq!(whole_state(&ed) == before, strict, "{edit}");
        }
    }
}

/// The layer made for a first figure is part of drawing the figure: undo
/// names the figure, not the layer.
#[test]
fn a_first_figure_names_the_step_it_shares_with_its_layer() {
    let mut ed = Editor::new(Document::new(64, 64, None).unwrap());
    let add = cmd(json!({"op":"add_shape_layer"}));
    let Outcome::LayerAdded { layer } = ed.apply_merging(add, 7).unwrap() else {
        panic!()
    };
    assert_eq!(ed.undo_label(), Some("add shape layer"));
    let figure = cmd(json!({"op":"add_figure","layer":layer,"kind":"rectangle",
        "rect":[10,10,40,40],"color":"#000000"}));
    let name = figure.label();
    ed.apply_merging(figure, 7).unwrap();
    assert_eq!(ed.undo_label(), Some(name));
    assert_eq!(ed.undo_step().unwrap().batch_label, name);
    ed.undo().unwrap();
    assert!(!ed.can_undo());
}
