//! Random sessions with random crashes, against the live editor.
//!
//! An editor and its session are driven like the window drives them: random
//! edits, undo, redo, slider drags (merge keys), rolled-back batches, random
//! step limits, a checkpoint at any moment. Then the program "crashes" (the
//! session is dropped), the session is recovered one way or the other, and
//! the editing goes on from what came back. At every crash each way of
//! recovering must give the document the live editor had.
//!
//! The long run is ignored by default:
//! `cargo test --offline --release -p sumi-format --test fault_history_random -- --ignored`

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::prelude::*;
use sumi_core::{Color, Command, Document, Editor, Target};
use sumi_format::history::{self, Replay, Session};
use sumi_format::snapshot;

#[derive(Clone, Debug)]
enum Step {
    Add,
    Delete(u8),
    Fill(u8, u8),
    Drag(u8, u8),
    Undo(u8),
    Redo(u8),
    Rollback,
    Checkpoint,
    /// What the window does every frame.
    Tick,
    Crash {
        full: bool,
    },
    /// Close the session and go on in a new one that starts here, with the
    /// undo steps from before (reopening a file, placing a picture).
    Rebase,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => Just(Step::Add),
        1 => any::<u8>().prop_map(Step::Delete),
        3 => (any::<u8>(), any::<u8>()).prop_map(|(l, v)| Step::Fill(l, v)),
        6 => (0u8..2, any::<u8>()).prop_map(|(l, v)| Step::Drag(l, v)),
        5 => (1u8..5).prop_map(Step::Undo),
        3 => (1u8..4).prop_map(Step::Redo),
        1 => Just(Step::Rollback),
        2 => Just(Step::Checkpoint),
        6 => Just(Step::Tick),
        2 => any::<bool>().prop_map(|full| Step::Crash { full }),
        1 => Just(Step::Rebase),
    ]
}

struct Live {
    root: PathBuf,
    ed: Editor,
    s: Option<Session>,
    limit: usize,
}

impl Live {
    fn journal(&mut self) {
        let s = self.s.as_mut().unwrap();
        for e in self.ed.take_recording() {
            s.record(&e.into()).unwrap();
        }
        self.ed.start_recording();
    }

    fn tick(&mut self) {
        let s = self.s.as_mut().unwrap();
        assert!(s.take_write_error().is_none());
        if s.checkpoint_due() {
            s.checkpoint(self.ed.document());
        }
    }

    fn settle(&mut self) {
        // One round writes the checkpoint, the next the lines behind it.
        for _ in 0..2 {
            self.tick();
            assert!(self.s.as_mut().unwrap().wait().is_none());
        }
    }

    fn crash(&mut self, full: bool) {
        self.settle();
        let dir = self.s.take().unwrap().dir().to_owned();
        let live = snapshot::encode(self.ed.document()).unwrap();
        let ways = [Replay::Full, Replay::Fast];
        for how in ways {
            let back = history::replay(&dir, how).unwrap_or_else(|e| panic!("{how:?}: {e}"));
            assert!(
                snapshot::encode(back.document()).unwrap() == live,
                "{how:?} gives another document"
            );
        }
        let back = history::recover(&dir, |_| {}).unwrap();
        assert!(back.stopped.is_none());
        assert!(snapshot::encode(back.editor.document()).unwrap() == live);
        self.ed = history::replay(&dir, ways[usize::from(!full)]).unwrap();
        self.ed.set_history_limit(self.limit);
        self.ed.start_recording();
        self.s = Some(Session::resume_crashed(&dir).unwrap());
    }
}

fn layer(ed: &Editor, n: u8) -> u32 {
    let layers = &ed.document().layers;
    layers
        .get(n as usize % layers.len().max(1))
        .map_or(9999, |l| l.id)
}

fn check(limit: usize, steps: Vec<Step>) {
    static N: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "sumi-fault-random-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let doc = Document::new(8, 8, None).unwrap();
    let mut s = Session::start(&root, &doc, None).unwrap();
    assert!(s.wait().is_none());
    let mut live = Live {
        root: root.clone(),
        ed: Editor::new(doc),
        s: Some(s),
        limit,
    };
    live.ed.set_history_limit(limit);
    live.ed.start_recording();
    let add = || Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    };
    for step in steps {
        let ed = &mut live.ed;
        // Edits may fail (nothing to undo, no layer left): then nothing is
        // recorded either.
        match step {
            Step::Add => drop(ed.apply(add())),
            Step::Delete(n) => {
                let layer = layer(ed, n);
                let _ = ed.apply(Command::DeleteLayer { layer });
            }
            Step::Fill(n, v) => {
                let layer = layer(ed, n);
                let _ = ed.apply(Command::Fill {
                    layer,
                    color: Color([v, 10, 20]),
                    opacity: 1.0,
                    target: Target::Pixels,
                });
            }
            Step::Drag(n, v) => {
                let layer = layer(ed, n);
                let cmd = Command::SetLayer {
                    layer,
                    name: None,
                    opacity: Some(f32::from(v) / 255.0),
                    visible: None,
                    blend: None,
                    clipping: None,
                    pass_through: None,
                    locks: None,
                    selection_source: None,
                };
                let _ = ed.apply_merging(cmd, u64::from(layer) << 8 | 1);
            }
            Step::Undo(n) => (0..n).for_each(|_| drop(ed.undo())),
            Step::Redo(n) => (0..n).for_each(|_| drop(ed.redo())),
            Step::Rollback => {
                let bad = Command::DeleteLayer { layer: 9999 };
                assert!(
                    ed.apply_group([add(), add(), bad], "batch", true)
                        .rolled_back
                );
            }
            Step::Checkpoint => {
                live.journal();
                live.s.as_mut().unwrap().checkpoint(live.ed.document());
            }
            Step::Tick => {
                live.journal();
                live.tick();
            }
            Step::Crash { full } => {
                live.journal();
                live.crash(full);
            }
            Step::Rebase => {
                live.journal();
                live.s.take().unwrap().close();
                let mut s = Session::start(&live.root, live.ed.document(), None).unwrap();
                assert!(s.wait().is_none());
                live.s = Some(s);
            }
        }
        live.journal();
    }
    live.crash(true);
    drop(live);
    let _ = std::fs::remove_dir_all(root);
}

fn config(cases: u32) -> ProptestConfig {
    ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config(24))]
    #[test]
    fn random_sessions_survive_random_crashes(
        limit in prop_oneof![Just(3usize), Just(200), Just(1000)],
        steps in prop::collection::vec(step(), 1..40),
    ) {
        check(limit, steps);
    }
}

proptest! {
    #![proptest_config(config(300))]
    #[test]
    #[ignore = "some minutes: many long sessions"]
    fn many_random_sessions_survive_random_crashes(
        limit in prop_oneof![Just(3usize), Just(200), Just(1000)],
        steps in prop::collection::vec(step(), 20..150),
    ) {
        check(limit, steps);
    }
}
