//! Fault injection for the recovery journal and its snapshots.
//!
//! The rule under test: after any interruption, recovery either gives back a
//! state the document really had, or an error. It never gives a picture that
//! was never on the canvas, and it never stops at an early state when the
//! files hold a later one.
//!
//! How the faults are made: a session is recorded once and its files are kept
//! in memory ([`Recording`]). Each case writes a damaged copy into a fresh
//! session folder and recovers it. No disk is filled and no process is killed
//! here; `crates/sumi-mcp/tests/fault_history_kill.rs` kills the real program.
//!
//! The exhaustive sweeps are ignored by default. Run them with
//! `cargo test --offline --release -p sumi-format --test fault_history -- --ignored`.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sumi_core::{
    BrushParams, Color, Command, Document, Editor, MaskInit, StrokePoint, Target, ToolKind,
};
use sumi_format::history::{self, Entry, Replay, Session};
use sumi_format::snapshot;

/// A folder of its own per test, removed at the end (also after a failure).
struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sumi-fault-history-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Root(dir)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Everything a snapshot keeps (pixels, tree, ids, selection) as one number.
fn print(doc: &Document) -> u64 {
    let mut h = DefaultHasher::new();
    snapshot::encode(doc).unwrap().hash(&mut h);
    h.finish()
}

fn apply(cmd: Command) -> Entry {
    merging(cmd, None)
}

fn merging(cmd: Command, merge: Option<u64>) -> Entry {
    Entry::Apply {
        cmd,
        merge,
        author: Default::default(),
        batch: None,
    }
}

fn stroke(layer: u32, y: f32, target: Target) -> Command {
    Command::Stroke {
        layer,
        brush: BrushParams {
            size: 7.0,
            color: Color([(y * 7.0) as u8, 90, 200]),
            ..ToolKind::Brush.preset()
        },
        points: (0..4)
            .map(|i| StrokePoint {
                x: 6.0 + 15.0 * i as f32,
                y: y + i as f32,
                pressure: 0.9,
                tip_angle: None,
            })
            .collect(),
        target,
        symmetry: None,
    }
}

fn add_layer() -> Entry {
    apply(Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    })
}

fn opacity(layer: u32, value: f32) -> Command {
    Command::SetLayer {
        layer,
        name: None,
        opacity: Some(value),
        visible: None,
        blend: None,
        clipping: None,
        pass_through: None,
        locks: None,
        selection_source: None,
    }
}

/// Do `e` in the editor as the window does; an edit that fails is not
/// journalled.
fn perform(ed: &mut Editor, e: &Entry) -> bool {
    match e.clone() {
        Entry::Apply { cmd, merge, .. } => match merge {
            Some(k) => ed.apply_merging(cmd, k).is_ok(),
            None => ed.apply(cmd).is_ok(),
        },
        Entry::Undo => ed.undo().is_ok(),
        Entry::Redo => ed.redo().is_ok(),
        Entry::ClearRedo => {
            ed.clear_redo();
            true
        }
        Entry::RestoreRedo => {
            ed.restore_redo();
            true
        }
        Entry::BeginBatch => {
            ed.begin_history_batch();
            true
        }
        Entry::EndBatch => {
            ed.end_history_batch();
            true
        }
        Entry::Saved { .. } | Entry::Moved { .. } => true,
    }
}

fn edit(ed: &mut Editor, s: &mut Session, e: Entry) {
    assert!(perform(ed, &e), "{e:?}");
    s.record(&e).unwrap();
}

/// A recorded session, its files in memory.
struct Recording {
    base: Vec<u8>,
    journal: Vec<u8>,
    /// `states[k]`: the document after `k` journal lines.
    states: Vec<u64>,
    /// `checkpoints[k]`: the checkpoint file written after `k` lines.
    checkpoints: Vec<Vec<u8>>,
}

impl Recording {
    /// The edits of a varied small session on a 64 x 64 canvas.
    fn varied(root: &Path) -> Self {
        let doc = Document::new(64, 64, Some(Color::WHITE)).unwrap();
        let a = doc.layers[0].id;
        let b = doc.next_id();
        let steps = vec![
            apply(stroke(a, 10.0, Target::Pixels)),
            add_layer(),
            apply(stroke(b, 20.0, Target::Pixels)),
            Entry::Undo,
            Entry::Redo,
            merging(opacity(b, 0.9), Some(5)),
            merging(opacity(b, 0.7), Some(5)),
            merging(opacity(b, 0.5), Some(5)),
            Entry::Undo,
            Entry::BeginBatch,
            apply(stroke(b, 30.0, Target::Pixels)),
            apply(stroke(a, 35.0, Target::Pixels)),
            Entry::EndBatch,
            apply(Command::AddMask {
                layer: b,
                init: MaskInit::RevealAll,
            }),
            apply(stroke(b, 22.0, Target::Mask)),
            Entry::Undo,
            Entry::Undo,
            Entry::Redo,
            apply(Command::SelectAll),
            apply(stroke(a, 50.0, Target::Pixels)),
            apply(Command::DeleteLayer { layer: b }),
            Entry::Undo,
        ];
        Self::of(root, doc, steps)
    }

    fn of(root: &Path, doc: Document, steps: Vec<Entry>) -> Self {
        let mut ed = Editor::new(doc.clone());
        let mut s = Session::start(root, &doc, None).unwrap();
        assert!(s.wait().is_none());
        let dir = s.dir().to_owned();
        let mut states = vec![print(ed.document())];
        let mut checkpoints = Vec::new();
        let mut take = |s: &mut Session, ed: &Editor| {
            s.checkpoint(ed.document());
            assert!(s.wait().is_none());
            checkpoints.push(fs::read(dir.join("checkpoint.snap")).unwrap());
        };
        take(&mut s, &ed);
        for e in steps {
            edit(&mut ed, &mut s, e);
            states.push(print(ed.document()));
            take(&mut s, &ed);
        }
        let base = fs::read(dir.join("base.snap")).unwrap();
        let journal = fs::read(dir.join("journal.jsonl")).unwrap();
        drop(s);
        fs::remove_dir_all(&dir).unwrap();
        Recording {
            base,
            journal,
            states,
            checkpoints,
        }
    }

    /// Byte offsets of the line ends: `ends()[k]` is the length of `k` lines.
    fn ends(&self) -> Vec<usize> {
        std::iter::once(0)
            .chain(
                self.journal
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| **b == b'\n')
                    .map(|(i, _)| i + 1),
            )
            .collect()
    }

    /// Write a crashed session with this journal (and checkpoint).
    fn crash(&self, root: &Path, journal: &[u8], checkpoint: Option<&[u8]>) -> PathBuf {
        let dir = root.join("1700000000000-1");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("base.snap"), &self.base).unwrap();
        fs::write(dir.join("meta.json"), br#"{"created":1700000000000}"#).unwrap();
        fs::write(dir.join("lock"), b"").unwrap();
        fs::write(dir.join("journal.jsonl"), journal).unwrap();
        if let Some(bytes) = checkpoint {
            fs::write(dir.join("checkpoint.snap"), bytes).unwrap();
        }
        dir
    }
}

/// Every cut: at each line end, one byte either side of it, and the middle.
fn cuts(ends: &[usize]) -> Vec<usize> {
    let mut cuts = vec![0];
    for w in ends.windows(2) {
        cuts.extend([w[0] + 1, (w[0] + w[1]) / 2, w[1] - 1, w[1]]);
    }
    cuts.dedup();
    cuts
}

/// How many whole lines a journal cut to `cut` bytes still has. A last line
/// that lost only its line feed is complete.
fn lines_at(ends: &[usize], cut: usize) -> usize {
    ends.iter()
        .skip(1)
        .take_while(|&&end| end <= cut + 1)
        .count()
}

fn check_cut(r: &Recording, root: &Path, ends: &[usize], cut: usize, zeros: bool) {
    let lines = lines_at(ends, cut);
    let mut bytes = r.journal[..cut].to_vec();
    if zeros {
        // NTFS keeps the new length but not the data when the power goes.
        bytes.resize(r.journal.len().next_multiple_of(4096), 0);
        // The zeros run into a line that lost its line feed: it is not whole.
        if ends.binary_search(&cut).is_err() {
            return check_zeros(r, root, ends, cut, &bytes);
        }
    }
    let dir = r.crash(root, &bytes, None);
    let info = history::list(root).pop().unwrap();
    assert_eq!((info.entries, info.damaged), (lines, None), "cut at {cut}");
    let back = history::replay(&dir, Replay::Full).unwrap();
    assert_eq!(print(back.document()), r.states[lines], "cut at {cut}");
    // Continuing it must not glue new lines to the torn one.
    let mut ed = back;
    let mut s = Session::resume_crashed(&dir).unwrap();
    edit(&mut ed, &mut s, add_layer());
    drop(s);
    let again = history::replay(&dir, Replay::Full).unwrap();
    assert_eq!(
        print(again.document()),
        print(ed.document()),
        "cut at {cut}"
    );
}

fn check_zeros(r: &Recording, root: &Path, ends: &[usize], cut: usize, bytes: &[u8]) {
    let whole = ends.iter().skip(1).take_while(|&&end| end <= cut).count();
    let dir = r.crash(root, bytes, None);
    let info = history::list(root).pop().unwrap();
    assert_eq!(
        (info.entries, info.damaged),
        (whole, None),
        "zeros at {cut}"
    );
    let back = history::replay(&dir, Replay::Full).unwrap();
    assert_eq!(print(back.document()), r.states[whole], "zeros at {cut}");
}

#[test]
fn a_journal_cut_anywhere_gives_the_state_of_its_whole_lines() {
    let root = Root::new("cut");
    let r = Recording::varied(&root.0);
    let ends = r.ends();
    assert_eq!(ends.len(), r.states.len());
    // An odd step, so that every kind of cut meets both kinds of tail.
    for (i, cut) in cuts(&ends).into_iter().enumerate().step_by(3) {
        check_cut(&r, &root.0, &ends, cut, i % 2 == 0);
    }
}

#[test]
#[ignore = "some minutes: every byte of the journal"]
fn a_journal_cut_at_every_byte_gives_the_state_of_its_whole_lines() {
    let root = Root::new("cut-all");
    let r = Recording::varied(&root.0);
    let ends = r.ends();
    for cut in 0..=r.journal.len() {
        check_cut(&r, &root.0, &ends, cut, false);
        check_cut(&r, &root.0, &ends, cut, true);
    }
}

/// Checkpoints are synced to disk and the journal is not, so after a power
/// loss the checkpoint can be ahead. It then holds the latest state.
#[test]
fn a_checkpoint_ahead_of_the_journal_is_used_and_never_mixed_with_new_edits() {
    check_ahead(9);
}

#[test]
#[ignore = "a minute or more: every checkpoint with every journal length"]
fn every_checkpoint_works_with_every_journal_length() {
    check_ahead(1);
}

fn check_ahead(step: usize) {
    let root = Root::new("ahead");
    let r = Recording::varied(&root.0);
    let ends = r.ends();
    for (n, checkpoint) in r.checkpoints.iter().enumerate().skip(1).step_by(step) {
        for k in (n % 2..ends.len()).step_by(step.div_ceil(2)) {
            let dir = r.crash(&root.0, &r.journal[..ends[k]], Some(checkpoint));
            let ed = history::replay(&dir, Replay::Fast)
                .unwrap_or_else(|e| panic!("checkpoint {n}, journal {k}: {e}"));
            assert_eq!(
                print(ed.document()),
                r.states[n.max(k)],
                "checkpoint {n}, journal {k}"
            );
            // Continue as the window does: the same session, or a new one
            // when it refuses. Either way the next crash gives this state.
            let mut ed = ed;
            let mut s = match Session::resume(&dir) {
                Ok(s) => s,
                Err(_) => {
                    let mut s = Session::start(&root.0, ed.document(), None).unwrap();
                    s.wait();
                    s
                }
            };
            let continued = s.dir().to_owned();
            for _ in 0..3 {
                edit(&mut ed, &mut s, add_layer());
            }
            drop(s);
            let next = history::replay(&continued, Replay::Fast).unwrap();
            assert_eq!(
                print(next.document()),
                print(ed.document()),
                "second crash; checkpoint {n}, journal {k}"
            );
            if continued != dir {
                fs::remove_dir_all(continued).unwrap();
            }
        }
    }
}

/// One slider drag is one undo step, however many changes it makes, and 200
/// changes are enough for a checkpoint. Undoing the drag afterwards goes back
/// to before it, not to where the checkpoint happened to be.
#[test]
fn undoing_a_drag_that_a_checkpoint_split_undoes_all_of_it() {
    let root = Root::new("split-drag");
    let doc = Document::new(64, 64, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    let mut ed = Editor::new(doc.clone());
    let mut s = Session::start(&root.0, &doc, None).unwrap();
    s.wait();
    // A drag as the first step of all could go on from one before the
    // session, and its undo would wait for a checkpoint.
    edit(&mut ed, &mut s, add_layer());
    for i in 0..199 {
        let v = 1.0 - i as f32 / 400.0;
        edit(&mut ed, &mut s, merging(opacity(id, v), Some(77)));
    }
    assert!(s.checkpoint_due());
    s.checkpoint(ed.document());
    s.wait();
    edit(&mut ed, &mut s, merging(opacity(id, 0.25), Some(77)));
    edit(&mut ed, &mut s, Entry::Undo);
    assert_eq!(ed.document().layers[0].props.opacity, 1.0);
    let dir = s.dir().to_owned();
    drop(s);
    for how in [Replay::Full, Replay::Fast] {
        let back = history::replay(&dir, how).unwrap();
        assert_eq!(back.document().layers[0].props.opacity, 1.0, "{how:?}");
    }
}

/// The step limit is a setting (up to 100000); recovery knows nothing of it.
#[test]
fn a_session_that_undid_more_than_200_steps_is_recoverable() {
    let root = Root::new("limit");
    let doc = Document::new(16, 16, None).unwrap();
    let id = doc.layers[0].id;
    let mut ed = Editor::new(doc.clone());
    ed.set_history_limit(1000);
    let mut s = Session::start(&root.0, &doc, None).unwrap();
    s.wait();
    for i in 0..300 {
        edit(&mut ed, &mut s, apply(opacity(id, i as f32 / 300.0)));
    }
    for _ in 0..250 {
        edit(&mut ed, &mut s, Entry::Undo);
    }
    edit(&mut ed, &mut s, add_layer());
    let dir = s.dir().to_owned();
    drop(s);
    for how in [Replay::Full, Replay::Fast] {
        let back = history::replay(&dir, how).unwrap();
        assert_eq!(print(back.document()), print(ed.document()));
    }
}

/// Reopening a saved file brings its undo history back, but its new session
/// starts from the file. Undoing past that start cannot be replayed from the
/// new base, so the session must save a snapshot of the result.
#[test]
fn undoing_past_the_start_of_a_reopened_session_is_recoverable() {
    let root = Root::new("past-start");
    let doc = Document::new(64, 64, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    let mut ed = Editor::new(doc);
    for y in [10.0, 20.0, 30.0] {
        ed.apply(stroke(id, y, Target::Pixels)).unwrap();
    }
    let mut s = Session::start(&root.0, ed.document(), None).unwrap();
    s.wait();
    let tick = |ed: &Editor, s: &mut Session| {
        // What the window does every frame and the server after every call.
        if s.checkpoint_due() {
            s.checkpoint(ed.document());
            s.wait();
        }
    };
    edit(&mut ed, &mut s, add_layer());
    tick(&ed, &mut s);
    let past = [
        Entry::Undo,
        Entry::Undo,
        Entry::Undo,
        Entry::Redo,
        add_layer(),
        Entry::Undo,
        Entry::Undo,
        apply(stroke(id, 40.0, Target::Pixels)),
    ];
    let dir = s.dir().to_owned();
    for (i, e) in past.into_iter().enumerate() {
        edit(&mut ed, &mut s, e);
        tick(&ed, &mut s);
        for how in [Replay::Fast, Replay::Full] {
            let back = history::replay(&dir, how).unwrap_or_else(|e| panic!("step {i}: {e}"));
            assert_eq!(print(back.document()), print(ed.document()), "step {i}");
        }
    }
}

/// Zeros can swallow line ends in the part of the journal a checkpoint
/// skips. Counting lines past them would replay from the wrong one.
#[test]
fn lost_line_ends_before_a_checkpoint_do_not_shift_the_replay() {
    let root = Root::new("lost-ends");
    let r = Recording::varied(&root.0);
    let ends = r.ends();
    for n in 4..r.states.len() - 2 {
        let mut journal = r.journal.clone();
        // lines 2 to 3 are gone, with the line end between them
        journal[ends[1]..ends[3] - 1].fill(0);
        let dir = r.crash(&root.0, &journal, Some(&r.checkpoints[n]));
        let back = history::replay(&dir, Replay::Fast).unwrap();
        let got = print(back.document());
        // Some of these checkpoints split a drag that is undone later: with
        // the base out of reach, recovery then ends before that undo.
        assert!(
            r.states[n..].contains(&got),
            "checkpoint {n}: a state that never followed the checkpoint"
        );
    }
}

#[test]
fn a_snapshot_cut_or_changed_is_refused() {
    check_bytes(11);
}

#[test]
#[ignore = "a minute: every byte of a snapshot"]
fn a_snapshot_cut_or_changed_at_every_byte_is_refused() {
    check_bytes(1);
}

fn check_bytes(step: usize) {
    let root = Root::new("bytes");
    let mut doc = Document::new(20, 20, Some(Color::WHITE)).unwrap();
    doc.layers[0].set_pixel(3, 4, [0.5, 0.25, 0.125, 1.0]);
    let good = snapshot::encode(&doc).unwrap();
    let want = print(&doc);
    let dir = root.0.join("1700000000000-1");
    fs::create_dir(&dir).unwrap();
    // Nothing but the right picture, or an error.
    let mut refused = 0;
    let mut check = |bytes: &[u8], what: &str, at: usize| {
        fs::write(dir.join("base.snap"), bytes).unwrap();
        match history::replay(&dir, Replay::Full) {
            Ok(back) => assert_eq!(print(back.document()), want, "{what} {at}"),
            Err(_) => refused += 1,
        }
    };
    check(&good, "whole", 0);
    for cut in (0..good.len()).step_by(step) {
        check(&good[..cut], "cut at", cut);
    }
    let mut bytes = good.clone();
    for i in (0..bytes.len()).step_by(step) {
        bytes[i] ^= 1 << (i % 8);
        check(&bytes, "changed byte", i);
        bytes[i] ^= 1 << (i % 8);
    }
    // Only cuts and changes in the 8 bytes of the check itself are harmless.
    assert!(refused >= 2 * ((good.len() - 8) / step), "{refused}");
}

#[test]
fn a_damaged_checkpoint_falls_back_to_the_base() {
    let root = Root::new("bad-checkpoint");
    let r = Recording::varied(&root.0);
    let last = *r.states.last().unwrap();
    let good = &r.checkpoints[12];
    for cut in [0, 7, 11, 40, good.len() / 2, good.len() - 20] {
        let dir = r.crash(&root.0, &r.journal, Some(&good[..cut]));
        // leftovers of an interrupted write
        fs::write(dir.join("checkpoint.tmp"), &good[..good.len() / 3]).unwrap();
        fs::write(dir.join("meta.tmp"), b"{").unwrap();
        let back = history::replay(&dir, Replay::Fast).unwrap();
        assert_eq!(print(back.document()), last, "cut at {cut}");
    }
}

/// With an unreadable base the checkpoint still has the whole picture.
#[test]
fn a_damaged_base_falls_back_to_the_checkpoint() {
    let root = Root::new("bad-base");
    let r = Recording::varied(&root.0);
    let dir = r.crash(&root.0, &r.journal, Some(r.checkpoints.last().unwrap()));
    fs::write(dir.join("base.snap"), &r.base[..r.base.len() / 2]).unwrap();
    for how in [Replay::Fast, Replay::Full] {
        let back = history::replay(&dir, how).unwrap();
        assert_eq!(print(back.document()), *r.states.last().unwrap(), "{how:?}");
    }
    // without one, it is an error and not an empty canvas
    fs::remove_file(dir.join("checkpoint.snap")).unwrap();
    for how in [Replay::Fast, Replay::Full] {
        assert!(history::replay(&dir, how).is_err());
    }
}

#[test]
fn a_failed_base_write_is_reported_even_after_a_checkpoint() {
    let root = Root::new("base-error");
    let doc = Document::new(16, 16, None).unwrap();
    let mut ed = Editor::new(doc.clone());
    let mut s = Session::start(&root.0, &doc, None).unwrap();
    assert!(s.wait().is_none());
    drop(s);
    // A folder where the temporary file goes makes every write fail. It has
    // to be there before the background writer is, so try a few sessions.
    let mut blocked = None;
    for _ in 0..200 {
        let s = Session::start(&root.0, &doc, None).unwrap();
        if fs::create_dir(s.dir().join("base.tmp")).is_ok() {
            blocked = Some(s);
            break;
        }
    }
    let Some(mut s) = blocked else {
        eprintln!("skipped: the writer was always first");
        return;
    };
    edit(&mut ed, &mut s, add_layer());
    std::thread::sleep(Duration::from_millis(100));
    if s.dir().join("base.snap").exists() {
        return;
    }
    s.checkpoint(ed.document());
    std::thread::sleep(Duration::from_millis(100));
    assert!(s.take_write_error().is_some());
}

/// Listing looks at the locks of other programs' sessions. Two programs
/// listing at once must not take each other for the owner.
#[test]
fn listing_from_several_programs_never_hides_a_crash() {
    let root = Root::new("listing");
    let r = Recording::of(
        &root.0,
        Document::new(8, 8, None).unwrap(),
        vec![add_layer()],
    );
    r.crash(&root.0, &r.journal, None);
    let hidden: usize = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    (0..200)
                        .filter(|_| history::crashed_count(&root.0) != 1)
                        .count()
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).sum()
    });
    assert_eq!(hidden, 0);
}

#[test]
fn a_session_can_be_claimed_while_others_are_listing() {
    let root = Root::new("claim");
    let r = Recording::of(
        &root.0,
        Document::new(8, 8, None).unwrap(),
        vec![add_layer()],
    );
    let dir = r.crash(&root.0, &r.journal, None);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let failed = std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    history::crashed_count(&root.0);
                }
            });
        }
        let failed = (0..100)
            .filter(|_| Session::resume_crashed(&dir).is_err())
            .count();
        stop.store(true, Ordering::Relaxed);
        failed
    });
    assert_eq!(failed, 0);
}

/// Exactly one of several programs gets a crashed session.
#[test]
fn only_one_program_recovers_a_session() {
    let root = Root::new("twice");
    let r = Recording::varied(&root.0);
    for _ in 0..20 {
        let dir = r.crash(&root.0, &r.journal, None);
        let barrier = std::sync::Barrier::new(4);
        let got: Vec<Session> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        Session::resume_crashed(&dir).ok()
                    })
                })
                .collect();
            threads
                .into_iter()
                .filter_map(|t| t.join().unwrap())
                .collect()
        });
        assert_eq!(got.len(), 1);
    }
}

/// An interrupted deletion must not leave something that looks like a
/// crashed session with an empty canvas.
#[cfg(windows)]
#[test]
fn an_interrupted_deletion_leaves_nothing_to_recover_wrongly() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = Root::new("half-deleted");
    let r = Recording::varied(&root.0);
    let last = *r.states.last().unwrap();
    for held in ["base.snap", "journal.jsonl", "checkpoint.snap", "meta.json"] {
        let dir = r.crash(&root.0, &r.journal, r.checkpoints.last().map(|c| &c[..]));
        let info = history::list(&root.0).pop().unwrap();
        // another program reads the file and does not let it be deleted
        let hold = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.join(held))
            .unwrap();
        assert!(history::delete(&info).is_err(), "{held}");
        drop(hold);
        for info in history::list(&root.0) {
            for how in [Replay::Fast, Replay::Full] {
                if let Ok(back) = history::replay(&info.dir, how) {
                    assert_eq!(print(back.document()), last, "{held} was held, {how:?}");
                }
            }
        }
    }
}

#[test]
fn a_history_folder_that_cannot_be_made_is_an_error() {
    let root = Root::new("no-folder");
    let file = root.0.join("file");
    fs::write(&file, b"mine").unwrap();
    let doc = Document::new(8, 8, None).unwrap();
    assert!(Session::start(&file, &doc, None).is_err());
    assert!(Session::start(&file.join("below"), &doc, None).is_err());
    assert!(history::list(&file).is_empty());
    assert_eq!(fs::read(&file).unwrap(), b"mine");
}

/// The window between an undo that reaches back past the session's start and
/// the checkpoint that makes it replayable: killed anywhere in it, the
/// session comes back in a state it had.
#[test]
fn a_crash_before_the_rescuing_checkpoint_gives_the_state_before_the_undo() {
    let root = Root::new("held");
    let doc = Document::new(64, 64, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    let mut ed = Editor::new(doc);
    ed.apply(stroke(id, 10.0, Target::Pixels)).unwrap();
    let mut s = Session::start(&root.0, ed.document(), None).unwrap();
    s.wait();
    let dir = s.dir().to_owned();
    edit(&mut ed, &mut s, add_layer());
    edit(&mut ed, &mut s, Entry::Undo);
    let before = print(ed.document());
    edit(&mut ed, &mut s, Entry::Undo);
    edit(&mut ed, &mut s, add_layer());
    assert!(s.checkpoint_due());
    // Killed here: nothing after the state before that undo is in the files.
    for how in [Replay::Fast, Replay::Full] {
        let back = history::replay(&dir, how).unwrap();
        assert_eq!(print(back.document()), before);
    }
    // Killed after the checkpoint, before the lines that waited for it.
    s.checkpoint(ed.document());
    while history::recover(&dir, |_| {}).is_ok_and(|r| print(r.editor.document()) == before) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let info = history::list(&root.0).pop().unwrap();
    assert_eq!((info.entries, info.damaged), (2, Some(3)));
    let back = history::recover(&dir, |_| {}).unwrap();
    assert!(!back.whole);
    assert_eq!(print(back.editor.document()), print(ed.document()));
    // And after them, with one more edit on top.
    edit(&mut ed, &mut s, add_layer());
    drop(s);
    let info = history::list(&root.0).pop().unwrap();
    assert_eq!((info.entries, info.damaged), (5, None));
    // Continued, such a session still keeps later undos replayable.
    let mut ed = history::replay(&dir, Replay::Full).unwrap();
    let mut s = Session::resume_crashed(&dir).unwrap();
    s.checkpoint(ed.document());
    s.wait();
    edit(&mut ed, &mut s, Entry::Undo);
    if s.checkpoint_due() {
        s.checkpoint(ed.document());
        s.wait();
    }
    drop(s);
    for how in [Replay::Fast, Replay::Full] {
        let back = history::replay(&dir, how).unwrap();
        assert_eq!(print(back.document()), print(ed.document()));
    }
}

/// Merge keys name a slider, so the first drag after a crash has the key of
/// the last one before it. Live and replayed, they are two steps.
#[test]
fn a_drag_after_recovery_is_a_step_of_its_own() {
    for how in [Replay::Fast, Replay::Full] {
        for checkpoint in [false, true] {
            let root = Root::new("key");
            let doc = Document::new(16, 16, None).unwrap();
            let id = doc.layers[0].id;
            let mut ed = Editor::new(doc.clone());
            let mut s = Session::start(&root.0, &doc, None).unwrap();
            s.wait();
            edit(&mut ed, &mut s, merging(opacity(id, 0.6), Some(9)));
            if checkpoint {
                s.checkpoint(ed.document());
                s.wait();
            }
            let dir = s.dir().to_owned();
            drop(s);
            let mut ed = history::replay(&dir, how).unwrap();
            let mut s = Session::resume(&dir).unwrap();
            edit(&mut ed, &mut s, merging(opacity(id, 0.3), Some(9)));
            edit(&mut ed, &mut s, Entry::Undo);
            assert_eq!(ed.document().layers[0].props.opacity, 0.6);
            drop(s);
            for again in [Replay::Fast, Replay::Full] {
                let back = history::replay(&dir, again).unwrap();
                assert_eq!(
                    back.document().layers[0].props.opacity,
                    0.6,
                    "recovered {how:?} (checkpoint: {checkpoint}), then {again:?}"
                );
            }
        }
    }
}

/// After recovering from a checkpoint, new edits get batch numbers the lines
/// before it do not have. Otherwise a later full recovery would undo an old
/// and a new batch as one.
#[test]
fn batch_numbers_go_on_after_a_checkpoint() {
    use sumi_core::command::HistoryScope;
    let root = Root::new("batches");
    let doc = Document::new(16, 16, None).unwrap();
    let mut ed = Editor::new(doc.clone());
    let mut s = Session::start(&root.0, &doc, None).unwrap();
    s.wait();
    let add = |ed: &mut Editor, s: &mut Session| {
        ed.start_recording();
        let Entry::Apply { cmd, .. } = add_layer() else {
            unreachable!()
        };
        ed.apply(cmd).unwrap();
        for e in ed.take_recording() {
            s.record(&e.into()).unwrap();
        }
    };
    add(&mut ed, &mut s);
    s.checkpoint(ed.document());
    s.wait();
    let dir = s.dir().to_owned();
    drop(s);
    let mut ed = history::replay(&dir, Replay::Fast).unwrap();
    let mut s = Session::resume(&dir).unwrap();
    add(&mut ed, &mut s);
    drop(s);
    let mut back = history::replay(&dir, Replay::Full).unwrap();
    let undone = back
        .move_history(false, HistoryScope::Batch, false)
        .unwrap();
    assert_eq!(undone.len(), 1);
}

/// Another program recovers, extends and closes the session between this
/// one's replay and its claim.
#[test]
fn a_session_changed_since_it_was_replayed_is_not_continued() {
    let root = Root::new("changed");
    let r = Recording::varied(&root.0);
    let dir = r.crash(&root.0, &r.journal, None);
    let stamp = history::Stamp::of(&dir).unwrap();
    drop(Session::resume_unchanged(&dir, &stamp).unwrap());
    let mut other = Session::resume(&dir).unwrap();
    other.record(&add_layer()).unwrap();
    other.close();
    let before = fs::read(dir.join("journal.jsonl")).unwrap();
    assert!(Session::resume_unchanged(&dir, &stamp).is_err());
    assert_eq!(fs::read(dir.join("journal.jsonl")).unwrap(), before);
    assert!(dir.join("closed").exists());
}

/// Cleanup deletes only what sumi made. A date and the name of a file are not
/// enough to tell.
#[test]
fn folders_that_only_look_like_sessions_are_left_alone() {
    let root = Root::new("album");
    let album = |name: &str, files: &[(&str, &str)]| {
        let dir = root.0.join(name);
        fs::create_dir(&dir).unwrap();
        for (file, text) in files {
            fs::write(dir.join(file), text).unwrap();
        }
        dir
    };
    let mine = [
        album("2026-12", &[("meta.json", r#"{"title":"December"}"#)]),
        album("20261224-1", &[("closed", "shop hours"), ("lock", "key")]),
        album(
            "20261224153000-2",
            &[("meta.json", r#"{"created":1}"#), ("lock", "")],
        ),
        album("2026-11", &[]),
    ];
    // left by a program that ended before its first snapshot
    let left = album("1700000000000-9", &[("lock", "")]);
    let old = album("123-4", &[("meta.json", r#"{"created":123}"#)]);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(history::prune(&root.0, Duration::ZERO, Duration::ZERO), 2);
    assert!(!left.exists() && !old.exists());
    assert!(mine.iter().all(|dir| dir.is_dir()));
    assert!(mine[0].join("meta.json").exists());
    assert!(!mine[0].join("lock").exists());
}

/// A cleanup that cannot delete one file of a session deletes none.
#[cfg(windows)]
#[test]
fn a_cleanup_that_fails_keeps_the_whole_session() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = Root::new("busy-file");
    let r = Recording::varied(&root.0);
    for busy in ["closed", "base.snap", "journal.jsonl", "meta.json"] {
        let dir = r.crash(&root.0, &r.journal, None);
        fs::write(dir.join("closed"), b"").unwrap();
        let hold = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.join(busy))
            .unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(history::prune(&root.0, Duration::ZERO, Duration::ZERO), 0);
        let back = history::replay(&dir, Replay::Full).unwrap();
        assert_eq!(print(back.document()), *r.states.last().unwrap(), "{busy}");
        drop(hold);
        assert_eq!(history::prune(&root.0, Duration::ZERO, Duration::ZERO), 1);
        assert!(!dir.exists());
    }
}

/// A block kept from a `.sai2` file can have any size.
#[test]
fn a_document_with_a_large_unknown_block_is_recoverable() {
    use sumi_core::layer::RawBlock;
    let root = Root::new("large-block");
    let mut doc = Document::new(4, 4, None).unwrap();
    let data = vec![7u8; (64 << 20) + 1];
    let tag = *b"abcd";
    doc.file_extra.blocks.push((
        RawBlock {
            tag,
            data: data.into(),
        },
        0,
    ));
    let mut s = Session::start(&root.0, &doc, None).unwrap();
    assert!(s.wait().is_none());
    let back = history::replay(s.dir(), Replay::Full).unwrap();
    assert!(back.document().file_extra.blocks == doc.file_extra.blocks);
}

/// What the reader would refuse is an error when it is written.
#[test]
fn a_snapshot_that_could_not_be_read_back_is_a_write_error() {
    let root = Root::new("unreadable");
    let mut doc = Document::new(4, 4, None).unwrap();
    doc.layers[0].props.opacity = f32::NAN;
    let mut s = Session::start(&root.0, &doc, None).unwrap();
    assert!(s.wait().is_some());
    assert!(!s.dir().join("base.snap").exists());
}

/// If the base could not be written, the first checkpoint still makes the
/// session recoverable.
#[test]
fn a_session_with_only_a_checkpoint_is_listed() {
    let root = Root::new("no-base");
    let r = Recording::varied(&root.0);
    let dir = r.crash(&root.0, &r.journal, Some(&r.checkpoints[9]));
    fs::remove_file(dir.join("base.snap")).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(history::prune(&root.0, Duration::ZERO, Duration::ZERO), 0);
    let info = history::list(&root.0).pop().unwrap();
    assert!(info.crashed);
    let back = history::replay(&info.dir, Replay::Fast).unwrap();
    assert_eq!(print(back.document()), *r.states.last().unwrap());
    // Undoing across the next checkpoint would need the base.
    assert!(Session::resume(&dir).is_err());
}

/// Without its journal a session is not where the user stopped, and must not
/// look as if it were.
#[test]
fn a_lost_journal_is_reported_as_damage() {
    let root = Root::new("no-journal");
    let r = Recording::varied(&root.0);
    let dir = r.crash(&root.0, &r.journal, None);
    fs::remove_file(dir.join("journal.jsonl")).unwrap();
    assert_eq!(history::list(&root.0)[0].damaged, Some(0));
    assert!(Session::resume(&dir).is_err());
}

/// Deleting the history folder in the Explorer while sumi runs must not
/// silently end the recording.
#[cfg(windows)]
#[test]
fn a_running_journal_cannot_be_deleted_or_overwritten() {
    let root = Root::new("delete-live");
    let doc = Document::new(8, 8, None).unwrap();
    let mut s = Session::start(&root.0, &doc, None).unwrap();
    s.wait();
    let journal = s.dir().join("journal.jsonl");
    assert!(fs::remove_file(&journal).is_err());
    assert!(fs::write(&journal, b"x").is_err());
    s.record(&add_layer()).unwrap();
    assert!(!fs::read(&journal).unwrap().is_empty());
    // Also with the folder gone as far as it goes, recording says so or works.
    let _ = fs::remove_dir_all(&root.0);
    s.record(&add_layer()).unwrap();
    assert_eq!(history::list(&root.0).len(), 0);
}

/// The clock is only used for ages. Set back, it must not delete anything or
/// make two sessions share a folder.
#[test]
fn sessions_from_the_future_are_kept_and_names_never_collide() {
    let root = Root::new("clock");
    let r = Recording::varied(&root.0);
    let dir = r.crash(&root.0, &r.journal, None);
    fs::write(dir.join("closed"), b"").unwrap();
    let future = std::time::SystemTime::now() + Duration::from_secs(86_400);
    fs::File::options()
        .write(true)
        .open(dir.join("journal.jsonl"))
        .unwrap()
        .set_modified(future)
        .unwrap();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(history::prune(&root.0, Duration::ZERO, Duration::ZERO), 0);
    let doc = Document::new(8, 8, None).unwrap();
    let dirs: Vec<PathBuf> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    (0..10)
                        .map(|_| {
                            let s = Session::start(&root.0, &doc, None).unwrap();
                            s.dir().to_owned()
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect()
    });
    let unique: std::collections::HashSet<_> = dirs.iter().collect();
    assert_eq!(unique.len(), 40);
}

/// Damage before a checkpoint can also take a whole line (as spaces, or with
/// its end). The checkpoint knows where its part of the journal ends, so the
/// lines after it are still found; from the base it is damage like any other.
#[test]
fn a_wiped_line_before_the_checkpoint_loses_nothing_after_it() {
    let root = Root::new("wiped");
    let r = Recording::varied(&root.0);
    let ends = r.ends();
    let last = *r.states.last().unwrap();
    for with_end in [false, true] {
        let mut journal = r.journal.clone();
        let end = ends[3] - usize::from(!with_end);
        journal[ends[2]..end].fill(b' ');
        let dir = r.crash(&root.0, &journal, Some(&r.checkpoints[9]));
        assert_eq!(history::list(&root.0)[0].damaged, Some(3));
        let back = history::replay(&dir, Replay::Fast).unwrap();
        assert_eq!(print(back.document()), last, "line end wiped: {with_end}");
        let back = history::recover(&dir, |_| {}).unwrap();
        assert_eq!(print(back.editor.document()), last);
        assert!(!back.whole);
    }
}

/// Opening a file brings back its recorded history only if the file is what
/// was saved: size, time and layer ids can be the same for another picture.
#[test]
fn a_replaced_file_does_not_get_the_history_of_the_old_one() {
    let root = Root::new("replaced");
    let file = root.0.join("canvas.sai2");
    let mut doc = Document::new(8, 8, None).unwrap();
    doc.layers[0].props.name = "AAA".into();
    let mut s = Session::start(&root.0, &doc, Some(&file)).unwrap();
    sumi_format::save(&doc, &file).unwrap();
    s.saved(&file).unwrap();
    s.close();
    let original = fs::read(&file).unwrap();
    let time = fs::metadata(&file).unwrap().modified().unwrap();
    let put = |bytes: &[u8]| {
        fs::write(&file, bytes).unwrap();
        let f = fs::File::options().write(true).open(&file).unwrap();
        f.set_modified(time).unwrap();
    };
    assert!(history::find_saved_for_reopen(&root.0, &file).is_some());
    doc.layers[0].props.name = "BBB".into();
    let other = sumi_format::save_bytes(&doc).unwrap();
    assert_eq!(other.len(), original.len());
    put(&other);
    assert!(history::find_saved_for_reopen(&root.0, &file).is_none());
    put(&original);
    assert!(history::find_saved_for_reopen(&root.0, &file).is_some());
}
