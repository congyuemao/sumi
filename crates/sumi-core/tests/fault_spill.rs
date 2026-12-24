//! Fault injection for undo history kept outside memory.
//!
//! The rule under test: an undo step whose data cannot be read back exactly
//! gives an error and leaves the document as it was; whatever happens to the
//! store, undo and redo never put back anything but the pixels that were
//! there. [`Faulty`] is a store that fails on command.
//!
//! The larger random sweep is ignored by default. Run it with
//! `cargo test --offline --release -p sumi-core --test fault_spill -- --ignored`.

use std::collections::HashMap;
use std::io::{Error, Result};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use proptest::prelude::*;
use sumi_core::{
    BrushParams, Color, Command, Document, Editor, LayerId, MaskInit, SpillStore, StrokePoint,
    Target, ToolKind,
};

/// What the store does wrong at the moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Fault {
    #[default]
    None,
    /// Reading gives an error.
    Read,
    /// Reading gives fewer bytes than were written.
    Short,
    /// Reading gives a changed byte, at this fraction of the record.
    Flip(f32),
    /// Reading gives another record's bytes.
    Other,
    Write,
    WritePanic,
    DiscardPanic,
}

#[derive(Default)]
struct Shared {
    fault: Fault,
    blobs: HashMap<u64, Vec<u8>>,
    next: u64,
}

#[derive(Clone, Default)]
struct Faulty(Arc<Mutex<Shared>>);

impl Faulty {
    /// The lock is poisoned on purpose by the panicking faults.
    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, fault: Fault) {
        self.lock().fault = fault;
    }

    fn stored(&self) -> usize {
        self.lock().blobs.len()
    }
}

impl SpillStore for Faulty {
    fn put(&mut self, bytes: Vec<u8>) -> Result<u64> {
        let mut s = self.lock();
        match s.fault {
            Fault::Write => return Err(Error::other("disk full")),
            Fault::WritePanic => panic!("injected: the store panics while writing"),
            _ => {}
        }
        s.next += 1;
        let id = s.next;
        s.blobs.insert(id, bytes);
        Ok(id)
    }

    fn get(&mut self, id: u64) -> Result<Vec<u8>> {
        let s = self.lock();
        let mut bytes = s
            .blobs
            .get(&id)
            .cloned()
            .ok_or_else(|| Error::other("gone"))?;
        match s.fault {
            Fault::Read => return Err(Error::other("read failed")),
            Fault::Short => bytes.truncate(bytes.len() / 2),
            Fault::Flip(at) => {
                let i = ((bytes.len() - 1) as f32 * at) as usize;
                bytes[i] ^= 0x10;
            }
            Fault::Other => {
                if let Some((_, other)) = s.blobs.iter().find(|(k, _)| **k != id) {
                    bytes.clone_from(other);
                }
            }
            _ => {}
        }
        Ok(bytes)
    }

    fn discard(&mut self, id: u64) {
        let mut s = self.lock();
        if s.fault == Fault::DiscardPanic {
            panic!("injected: the store panics while discarding");
        }
        s.blobs.remove(&id);
    }
}

/// Everything about a document that undo must bring back.
#[derive(Clone, Debug, PartialEq)]
struct State {
    pixels: Vec<u8>,
    infos: Vec<sumi_core::layer::LayerInfo>,
    size: (u32, u32),
    masks: Vec<Option<sumi_core::LayerMask>>,
    selection: Option<(i32, i32, i32, i32)>,
}

fn state(ed: &Editor) -> State {
    let d = ed.document();
    State {
        pixels: d.render_rgba8(),
        infos: d.layer_infos(),
        size: (d.width, d.height),
        masks: d.walk().iter().map(|l| l.mask.clone()).collect(),
        selection: d.selection_bounds(),
    }
}

fn stroke(layer: LayerId, y: f32, target: Target) -> Command {
    Command::Stroke {
        symmetry: None,
        layer,
        brush: BrushParams {
            size: 9.0,
            color: Color([30, (y * 3.0) as u8, 200]),
            ..ToolKind::Brush.preset()
        },
        points: (0..4)
            .map(|i| StrokePoint {
                x: 5.0 + i as f32 * 16.0,
                y,
                pressure: 0.8,
                tip_angle: None,
            })
            .collect(),
        target,
    }
}

/// An editor with everything but the newest step in `store`, and the state
/// before each step.
fn spilled(store: &Faulty) -> (Editor, Vec<State>) {
    let doc = Document::new(64, 64, Some(Color::WHITE)).unwrap();
    let a = doc.layers[0].id;
    let mut ed = Editor::new(doc);
    ed.set_spill(Box::new(store.clone()), 0);
    let mut states = vec![state(&ed)];
    for i in 0..6 {
        ed.apply(stroke(a, 8.0 + 9.0 * i as f32, Target::Pixels))
            .unwrap();
        states.push(state(&ed));
    }
    ed.wait_for_spill();
    assert!(ed.spill_error().is_none());
    assert!(store.stored() >= 4);
    (ed, states)
}

#[test]
fn a_step_that_cannot_be_read_back_is_an_error_and_changes_nothing() {
    let mut faults = vec![Fault::Read, Fault::Short, Fault::Other];
    faults.extend((0..=6).map(|i| Fault::Flip(i as f32 / 6.0)));
    for fault in faults {
        let store = Faulty::default();
        let (mut ed, states) = spilled(&store);
        ed.undo().unwrap(); // the newest step never left memory
        store.set(fault);
        let label = ed.undo_label();
        for _ in 0..2 {
            let error = ed.undo().expect_err("a damaged step was undone");
            assert!(!error.to_string().is_empty());
            assert_eq!(state(&ed), states[5], "{fault:?} changed the document");
            assert_eq!(ed.undo_label(), label, "{fault:?} lost the step");
        }
        // The document is still usable: draw, and take that back.
        let a = ed.document().layers[0].id;
        ed.apply(stroke(a, 60.0, Target::Pixels)).unwrap();
        ed.undo().unwrap();
        assert_eq!(state(&ed), states[5]);
        // A passing fault (a file another program held) loses nothing.
        store.set(Fault::None);
        for want in states[..5].iter().rev() {
            ed.undo().unwrap();
            assert_eq!(&state(&ed), want);
        }
        for want in &states[1..5] {
            ed.redo().unwrap();
            assert_eq!(&state(&ed), want);
        }
    }
}

#[test]
fn a_store_that_fails_or_panics_keeps_every_step_in_memory() {
    for fault in [Fault::Write, Fault::WritePanic, Fault::DiscardPanic] {
        let store = Faulty::default();
        let (mut ed, mut states) = spilled(&store);
        let a = ed.document().layers[0].id;
        store.set(fault);
        // Undoing reads a step back and so discards it from the store.
        for _ in 0..3 {
            ed.undo().unwrap();
            states.pop();
            assert_eq!(Some(&state(&ed)), states.last());
        }
        for i in 0..4 {
            ed.apply(stroke(a, 5.0 + 11.0 * i as f32, Target::Pixels))
                .unwrap();
            states.push(state(&ed));
        }
        // Waiting must end although the store is broken.
        let (done, wait) = mpsc::channel();
        let ed = std::thread::spawn(move || {
            ed.wait_for_spill();
            done.send(()).unwrap();
            ed
        });
        wait.recv_timeout(Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("{fault:?}: waiting for the writer never ended"));
        let mut ed = ed.join().unwrap();
        assert!(!ed.spill_busy(), "{fault:?}: the writer is busy for ever");
        store.set(Fault::None);
        for want in states.iter().rev().skip(1) {
            ed.undo().unwrap();
            assert_eq!(&state(&ed), want, "{fault:?}");
        }
        for want in states.iter().skip(1) {
            ed.redo().unwrap();
            assert_eq!(&state(&ed), want, "{fault:?}");
        }
    }
}

/// A store whose writes wait until they are let through.
struct Gated(Faulty, mpsc::Receiver<()>, mpsc::Sender<()>);

impl SpillStore for Gated {
    fn put(&mut self, bytes: Vec<u8>) -> Result<u64> {
        let _ = self.2.send(());
        let _ = self.1.recv();
        self.0.put(bytes)
    }
    fn get(&mut self, id: u64) -> Result<Vec<u8>> {
        self.0.get(id)
    }
    fn discard(&mut self, id: u64) {
        self.0.discard(id);
    }
}

/// A step can be undone or dropped while it is being written. Its copy in
/// the store then belongs to nobody and must not stay there.
#[test]
fn a_step_taken_back_during_its_write_leaves_nothing_in_the_store() {
    for drop_it in [false, true] {
        let store = Faulty::default();
        let (go, gate) = mpsc::channel();
        let (started, writing) = mpsc::channel();
        let doc = Document::new(64, 64, Some(Color::WHITE)).unwrap();
        let a = doc.layers[0].id;
        let mut ed = Editor::new(doc);
        ed.set_spill(Box::new(Gated(store.clone(), gate, started)), 0);
        for i in 0..3 {
            ed.apply(stroke(a, 10.0 + 10.0 * i as f32, Target::Pixels))
                .unwrap();
        }
        writing.recv_timeout(Duration::from_secs(20)).unwrap();
        if drop_it {
            ed.set_history_limit(1);
        } else {
            ed.undo().unwrap();
            ed.undo().unwrap();
        }
        for _ in 0..10 {
            go.send(()).unwrap();
        }
        // The undone steps are redo steps now, and stored as such.
        ed.clear_redo();
        // No step is left in the store. The writer discards in its own time.
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while (ed.spill_busy() || store.stored() > 0) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(store.stored(), 0, "dropped during the write: {drop_it}");
    }
}

#[test]
fn changing_the_store_or_budget_keeps_every_step() {
    let (old, new) = (Faulty::default(), Faulty::default());
    let (mut ed, states) = spilled(&old);
    ed.set_spill(Box::new(new.clone()), 0);
    ed.undo().unwrap();
    ed.undo().unwrap();
    assert_eq!(state(&ed), states[4]);
    ed.set_spill(Box::new(Faulty::default()), usize::MAX);
    ed.set_spill(Box::new(new), 1);
    for want in states[..4].iter().rev() {
        ed.undo().unwrap();
        assert_eq!(&state(&ed), want);
    }
    for want in &states[1..] {
        ed.redo().unwrap();
        assert_eq!(&state(&ed), want);
    }
}

/// Closing a document must not wait for undo data nobody will read.
#[test]
fn closing_does_not_write_what_still_waits() {
    let store = Faulty::default();
    let (go, gate) = mpsc::channel();
    let (started, writing) = mpsc::channel();
    let doc = Document::new(64, 64, Some(Color::WHITE)).unwrap();
    let a = doc.layers[0].id;
    let mut ed = Editor::new(doc);
    ed.set_spill(Box::new(Gated(store, gate, started)), 0);
    for i in 0..6 {
        ed.apply(stroke(a, 10.0 + 8.0 * i as f32, Target::Pixels))
            .unwrap();
    }
    writing.recv_timeout(Duration::from_secs(20)).unwrap();
    let (about_to, begun) = mpsc::channel();
    let closing = std::thread::spawn(move || {
        about_to.send(()).unwrap();
        drop(ed);
    });
    // Closing first says so and then waits for the record being written,
    // which cannot be seen from here: give it ample time to get there.
    begun.recv().unwrap();
    std::thread::sleep(Duration::from_millis(400));
    for _ in 0..10 {
        let _ = go.send(());
    }
    closing.join().unwrap();
    assert_eq!(writing.iter().count(), 0, "records written after closing");
}

/// Packing a record can take long; undoing a stored step must not wait.
#[test]
fn undoing_a_stored_step_does_not_wait_for_packing() {
    static PACK: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>> = Mutex::new(None);
    fn pack(bytes: Vec<u8>) -> Result<Vec<u8>> {
        if let Some((started, go)) = PACK.lock().unwrap().take() {
            started.send(()).unwrap();
            let _ = go.recv_timeout(Duration::from_secs(20));
        }
        Ok(bytes)
    }
    struct Packing(Faulty);
    impl SpillStore for Packing {
        fn put(&mut self, _: Vec<u8>) -> Result<u64> {
            unreachable!("the store packs")
        }
        fn packer(&self) -> Option<fn(Vec<u8>) -> Result<Vec<u8>>> {
            Some(pack)
        }
        fn put_packed(&mut self, bytes: Vec<u8>) -> Result<u64> {
            self.0.put(bytes)
        }
        fn get(&mut self, id: u64) -> Result<Vec<u8>> {
            self.0.get(id)
        }
        fn discard(&mut self, id: u64) {
            self.0.discard(id);
        }
    }
    let doc = Document::new(64, 64, Some(Color::WHITE)).unwrap();
    let a = doc.layers[0].id;
    let mut ed = Editor::new(doc);
    ed.set_spill(Box::new(Packing(Faulty::default())), 0);
    let mut states = vec![state(&ed)];
    let mut draw = |ed: &mut Editor, y: f32| {
        ed.apply(stroke(a, y, Target::Pixels)).unwrap();
        states.push(state(ed));
    };
    for y in [10.0, 20.0, 30.0] {
        draw(&mut ed, y);
    }
    ed.wait_for_spill();
    // The next record to be moved out gets stuck while it is packed.
    let (started, packing) = mpsc::channel();
    let (go, gate) = mpsc::channel();
    *PACK.lock().unwrap() = Some((started, gate));
    draw(&mut ed, 40.0);
    packing.recv_timeout(Duration::from_secs(20)).unwrap();
    let begin = std::time::Instant::now();
    for want in states.iter().rev().skip(1).take(3) {
        ed.undo().unwrap();
        assert_eq!(&state(&ed), want);
    }
    assert!(begin.elapsed() < Duration::from_secs(15), "undo waited");
    go.send(()).unwrap();
}

/// `InsertLayerData` carries the layout of the spilled records, and arrives
/// from the clipboard, a journal or an MCP client. Whatever it holds, it is
/// a layer or an error: never a panic, a huge allocation or an overflowing
/// stack (each of which ends the program with the picture in it).
#[test]
fn damaged_layer_data_is_an_error() {
    let mut doc = Document::new(16, 16, Some(Color::WHITE)).unwrap();
    doc.layers[0].set_pixel(1, 1, [1.0, 0.0, 0.0, 1.0]);
    let good = doc.layer_data(doc.layers[0].id).unwrap();
    let mut ed = Editor::new(doc);
    let mut insert = |data: Vec<u8>| {
        ed.apply(Command::InsertLayerData { above: None, data })
            .map(|_| ed.undo().unwrap())
            .is_ok()
    };
    assert!(insert(good.clone()));
    for cut in (0..good.len().min(600)).chain([good.len() - 1]) {
        assert!(!insert(good[..cut].to_vec()), "cut at {cut}");
    }
    // Every length and count in the header, made as large as it gets.
    for at in (0..500).chain(good.len() - 60..good.len() - 8) {
        for big in [&[0xff; 4][..], &[0xff; 8], &[0xff, 0xff, 0xff, 0x7f]] {
            let mut bytes = good.clone();
            bytes[at..at + big.len()].copy_from_slice(big);
            insert(bytes);
        }
    }
    // A step with 2^32 tiles, and groups inside groups inside groups.
    for kind in [0u8, 1] {
        let mut tiles = vec![kind];
        tiles.extend(1u32.to_le_bytes());
        tiles.extend(u32::MAX.to_le_bytes());
        assert!(!insert(tiles));
    }
    let mut canvas = vec![10u8];
    canvas.extend([16, 0, 0, 0, 16, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
    assert!(!insert(canvas));
    let deep: Vec<u8> = [9u8, 1, 0, 0, 0].repeat(200_000);
    assert!(!insert(deep));
}

// ---- random edits against an editor that keeps everything in memory ----

#[derive(Clone, Debug)]
enum Step {
    Do(u8, u8, u8),
    Merge(u8, u8),
    Undo,
    Redo,
    /// A batch that ends in a failing command and is taken back.
    Rollback(u8),
    Budget(usize),
    Limit(usize),
    Wait,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        8 => (0u8..16, any::<u8>(), any::<u8>()).prop_map(|(k, a, b)| Step::Do(k, a, b)),
        2 => (0u8..2, any::<u8>()).prop_map(|(k, v)| Step::Merge(k, v)),
        5 => Just(Step::Undo),
        3 => Just(Step::Redo),
        1 => any::<u8>().prop_map(Step::Rollback),
        1 => prop_oneof![Just(0usize), Just(1), Just(300_000), Just(2_000_000)]
            .prop_map(Step::Budget),
        1 => (3usize..12).prop_map(Step::Limit),
        1 => Just(Step::Wait),
    ]
}

/// A command for the current document; many fail, which is part of the test.
fn command(doc: &Document, kind: u8, a: u8, b: u8) -> Command {
    let layers = doc.walk();
    let id = layers
        .get(a as usize % layers.len().max(1))
        .map_or(1, |l| l.id);
    let other = layers
        .get(b as usize % layers.len().max(1))
        .map_or(1, |l| l.id);
    let y = f32::from(b % 64);
    match kind {
        0 | 1 => stroke(id, y, Target::Pixels),
        2 => stroke(id, y, Target::Mask),
        3 => Command::AddLayer {
            name: None,
            above: Some(id),
            parent: None,
        },
        4 => Command::DeleteLayer { layer: id },
        5 => Command::DuplicateLayer { layer: id },
        6 => Command::AddMask {
            layer: id,
            init: MaskInit::RevealAll,
        },
        7 => Command::InvertMask { layer: id },
        8 => Command::SelectRect {
            x0: f64::from(a % 40),
            y0: 3.0,
            x1: 60.0,
            y1: f64::from(y) + 5.0,
            combine: Default::default(),
        },
        9 => Command::Deselect,
        10 => Command::GroupLayers {
            layers: vec![id, other],
            name: None,
        },
        11 => Command::MoveLayer {
            layer: id,
            parent: None,
            index: b as usize % 4,
        },
        12 => Command::MovePixels {
            layer: id,
            dx: i32::from(a % 9) - 4,
            dy: i32::from(b % 9) - 4,
        },
        13 => Command::Fill {
            layer: id,
            color: Color([a, b, 77]),
            opacity: 0.5,
            target: Target::Pixels,
        },
        14 => Command::RotateCanvas90 {
            clockwise: a.is_multiple_of(2),
        },
        _ => Command::MergeDown {
            layer: id,
            keep_upper: false,
        },
    }
}

fn opacity(doc: &Document, value: u8) -> Command {
    Command::SetLayer {
        layer: doc.layers.first().map_or(1, |l| l.id),
        name: None,
        opacity: Some(f32::from(value) / 255.0),
        visible: None,
        blend: None,
        clipping: None,
        pass_through: None,
        locks: None,
        selection_source: None,
    }
}

fn check_random(steps: Vec<Step>) {
    let doc = Document::new(64, 48, Some(Color::WHITE)).unwrap();
    let mut plain = Editor::new(doc.clone());
    let mut ed = Editor::new(doc);
    ed.set_spill(Box::new(Faulty::default()), 0);
    let agree = |a: &Editor, b: &Editor, what: &dyn std::fmt::Debug| {
        assert_eq!(state(a), state(b), "after {what:?}");
        assert_eq!(a.undo_label(), b.undo_label(), "after {what:?}");
        assert_eq!(a.redo_label(), b.redo_label(), "after {what:?}");
    };
    for step in steps {
        match step.clone() {
            Step::Do(kind, a, b) => {
                let cmd = command(plain.document(), kind, a, b);
                let done = plain.apply(cmd.clone()).is_ok();
                assert_eq!(done, ed.apply(cmd).is_ok());
            }
            Step::Merge(key, value) => {
                let cmd = opacity(plain.document(), value);
                let done = plain.apply_merging(cmd.clone(), key.into()).is_ok();
                assert_eq!(done, ed.apply_merging(cmd, key.into()).is_ok());
            }
            Step::Undo => assert_eq!(plain.undo().is_ok(), ed.undo().is_ok()),
            Step::Redo => assert_eq!(plain.redo().is_ok(), ed.redo().is_ok()),
            Step::Rollback(v) => {
                let cmds = [
                    command(plain.document(), 0, v, v),
                    command(plain.document(), 13, v, v),
                    Command::DeleteLayer { layer: 99_999 },
                ];
                let a = plain.apply_group(cmds.clone(), "batch", true);
                let b = ed.apply_group(cmds, "batch", true);
                assert_eq!(a.rolled_back, b.rolled_back);
            }
            Step::Budget(n) => ed.set_spill(Box::new(Faulty::default()), n),
            Step::Limit(n) => {
                plain.set_history_limit(n);
                ed.set_history_limit(n);
            }
            Step::Wait => ed.wait_for_spill(),
        }
        agree(&plain, &ed, &step);
    }
    while plain.can_undo() {
        plain.undo().unwrap();
        ed.undo().unwrap();
        agree(&plain, &ed, &"unwinding");
    }
    while plain.can_redo() {
        plain.redo().unwrap();
        ed.redo().unwrap();
        agree(&plain, &ed, &"rewinding");
    }
    assert!(ed.spill_error().is_none());
}

/// Failures are reported with the steps that made them; no files are written.
fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config(12))]
    #[test]
    fn random_edits_spilled_or_not_agree(steps in prop::collection::vec(step(), 1..40)) {
        check_random(steps);
    }
}

proptest! {
    #![proptest_config(config(3000))]
    #[test]
    #[ignore = "some minutes: many long random sessions"]
    fn many_random_edits_spilled_or_not_agree(steps in prop::collection::vec(step(), 20..120)) {
        check_random(steps);
    }
}
