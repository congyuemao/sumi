//! Undo history moved out of memory behaves exactly like history in memory.

use super::*;
use crate::brush::ToolKind;
use crate::layer::{Foreign, RawBlock, VectorKind};

#[derive(Debug, PartialEq)]
struct State {
    pixels: Vec<u8>,
    infos: Vec<crate::layer::LayerInfo>,
    size: (u32, u32),
    selection: Option<(i32, i32, i32, i32)>,
    masks: Vec<Option<crate::layer::LayerMask>>,
}

fn state(ed: &Editor) -> State {
    let d = ed.document();
    State {
        pixels: d.render_rgba8(),
        infos: d.layer_infos(),
        size: (d.width, d.height),
        selection: d.selection_bounds(),
        masks: d.walk().iter().map(|l| l.mask.clone()).collect(),
    }
}

fn stroke(layer: LayerId, y: f32, target: Target) -> Command {
    Command::Stroke {
        symmetry: None,
        layer,
        brush: BrushParams {
            size: 20.0,
            color: Color([30, 120, 200]),
            ..ToolKind::Brush.preset()
        },
        points: (0..20)
            .map(|i| StrokePoint {
                x: 10.0 + i as f32 * 14.0,
                y,
                pressure: 0.8,
                tip_angle: None,
            })
            .collect(),
        target,
    }
}

#[test]
fn spilled_history_undoes_and_redoes_exactly() {
    let doc = Document::new(300, 300, Some(Color::WHITE)).unwrap();
    let a = doc.layers[0].id;
    let mut ed = Editor::new(doc);
    // everything but the newest step leaves memory at once
    ed.set_spill(Box::new(MemorySpill::default()), 0);
    let mut states = vec![state(&ed)];
    let mut step = |ed: &mut Editor, cmd: Command| -> Outcome {
        let out = ed.apply(cmd).unwrap();
        states.push(state(ed));
        out
    };
    step(&mut ed, stroke(a, 40.0, Target::Pixels));
    let b = match step(
        &mut ed,
        Command::AddLayer {
            name: Some("b".into()),
            above: None,
            parent: None,
        },
    ) {
        Outcome::LayerAdded { layer } => layer,
        _ => unreachable!(),
    };
    step(&mut ed, stroke(b, 120.0, Target::Pixels));
    step(
        &mut ed,
        Command::AddMask {
            layer: b,
            init: MaskInit::RevealAll,
        },
    );
    step(&mut ed, stroke(b, 125.0, Target::Mask));
    step(
        &mut ed,
        Command::SetMaskEnabled {
            layer: b,
            enabled: false,
        },
    );
    step(
        &mut ed,
        Command::SelectRect {
            x0: 50.0,
            y0: 50.0,
            x1: 200.0,
            y1: 200.0,
            combine: Default::default(),
        },
    );
    step(
        &mut ed,
        Command::MovePixels {
            layer: b,
            dx: 7,
            dy: -3,
        },
    );
    step(&mut ed, Command::Deselect);
    let f = match step(
        &mut ed,
        Command::GroupLayers {
            layers: vec![b],
            name: None,
        },
    ) {
        Outcome::LayerAdded { layer } => layer,
        _ => unreachable!(),
    };
    step(
        &mut ed,
        Command::SetLayer {
            layer: f,
            name: Some("folder".into()),
            opacity: Some(0.7),
            visible: None,
            blend: None,
            clipping: None,
            pass_through: None,
            locks: None,
            selection_source: None,
        },
    );
    step(
        &mut ed,
        Command::MoveLayer {
            layer: f,
            parent: None,
            index: 0,
        },
    );
    // a deleted folder with a masked layer and a vector layer inside
    {
        let mut doc = ed.document().clone();
        let mut pen = Layer::new(90, "pen");
        pen.foreign = Some(Foreign {
            kind: VectorKind::Linework,
            tag: *b"liwk",
            blocks: vec![RawBlock {
                tag: *b"liwk",
                data: std::sync::Arc::from(&[9u8, 8, 7][..]),
            }],
        });
        doc.siblings_mut(Some(f)).unwrap().push(pen);
        // (built outside the editor; the editor is rebuilt around it)
        ed = Editor::new(doc);
        ed.set_spill(Box::new(MemorySpill::default()), 0);
        states = vec![state(&ed)];
    }
    let mut step = |ed: &mut Editor, cmd: Command| {
        ed.apply(cmd).unwrap();
        states.push(state(ed));
    };
    step(&mut ed, Command::DeleteLayer { layer: f });
    step(
        &mut ed,
        Command::ResizeCanvas {
            width: 200,
            height: 260,
            anchor: Anchor::TopLeft,
        },
    );
    step(&mut ed, stroke(a, 80.0, Target::Pixels));
    step(&mut ed, Command::FlipCanvas { horizontal: false });
    assert!(ed.spilled_steps() >= 3, "{}", ed.spilled_steps());
    // records count as moved out once the writer thread has stored them
    // (measuring before that failed whenever the thread was slow)
    ed.wait_for_spill();
    assert!(
        ed.history_memory() < 300 * 300 * 8 * 4,
        "{}",
        ed.history_memory()
    );
    // all the way back, then forward again
    for want in states.iter().rev().skip(1) {
        ed.undo().unwrap();
        assert_eq!(&state(&ed), want);
    }
    assert!(ed.undo().is_err());
    for want in states.iter().skip(1) {
        ed.redo().unwrap();
        assert_eq!(&state(&ed), want);
    }
    assert!(ed.spill_error().is_none());
}

#[test]
fn the_first_part_of_the_session_survives_spilling_too() {
    // same as above for the steps before the vector layer was added
    let doc = Document::new(200, 200, Some(Color::WHITE)).unwrap();
    let a = doc.layers[0].id;
    let mut plain = Editor::new(doc.clone());
    let mut spilled = Editor::new(doc);
    spilled.set_spill(Box::new(MemorySpill::default()), 1);
    let cmds = vec![
        stroke(a, 30.0, Target::Pixels),
        Command::AddMask {
            layer: a,
            init: MaskInit::HideAll,
        },
        stroke(a, 60.0, Target::Mask),
        Command::InvertMask { layer: a },
        Command::SelectAll,
        Command::GrowSelection {
            pixels: 3,
            grow: false,
        },
        stroke(a, 90.0, Target::Pixels),
        Command::RotateCanvas90 { clockwise: true },
    ];
    for c in cmds {
        plain.apply(c.clone()).unwrap();
        spilled.apply(c).unwrap();
    }
    assert!(spilled.spilled_steps() > 0);
    loop {
        let (a, b) = (plain.undo(), spilled.undo());
        assert_eq!(a.is_ok(), b.is_ok());
        assert_eq!(state(&plain), state(&spilled));
        if a.is_err() {
            break;
        }
    }
    while plain.redo().is_ok() {
        spilled.redo().unwrap();
        assert_eq!(state(&plain), state(&spilled));
    }
}
