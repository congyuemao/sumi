//! Snapshots and the journal: a crashed session comes back exactly.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sumi_core::{
    BrushParams, Color, Command, Document, Editor, Layer, Locks, StrokePoint, Target, ToolKind,
    layer::{Foreign, RawBlock, VectorKind},
};
use sumi_format::history::{self, Entry, Replay, Session};
use sumi_format::snapshot;

fn temp_root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sumi-history-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn journal_keeps_authors_batch_boundaries_and_history_after_rollback() {
    use sumi_core::command::{Author, HistoryScope, RecordedEdit};
    let root = temp_root("batch-tags");
    let doc = Document::new(8, 8, None).unwrap();
    let mut session = Session::start(&root, &doc, None).unwrap();
    let mut ed = Editor::new(doc);
    ed.start_recording();
    let add = || Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    };
    for _ in 0..200 {
        ed.apply(add()).unwrap();
    }
    // A redo step the rolled-back call must give back.
    ed.undo().unwrap();
    ed.set_author(Author::Agent);
    // Two steps go past the 200-step limit before the failure.
    let bad = Command::DeleteLayer { layer: 9999 };
    assert!(
        ed.apply_group([add(), add(), bad], "batch", true)
            .rolled_back
    );
    assert_eq!(ed.redo_step().unwrap().author, Author::User);
    for change in ed.take_recording() {
        session
            .record(&match change {
                RecordedEdit::Apply {
                    cmd,
                    merge,
                    author,
                    batch,
                } => Entry::Apply {
                    cmd: *cmd,
                    merge,
                    author,
                    batch: Some(batch),
                },
                RecordedEdit::Undo => Entry::Undo,
                RecordedEdit::Redo => Entry::Redo,
                RecordedEdit::ClearRedo => Entry::ClearRedo,
                RecordedEdit::RestoreRedo => Entry::RestoreRedo,
                RecordedEdit::BeginBatch => Entry::BeginBatch,
                RecordedEdit::EndBatch => Entry::EndBatch,
            })
            .unwrap();
    }
    session.wait();
    let mut back = history::replay(session.dir(), Replay::Full).unwrap();
    assert_eq!(back.redo_step().unwrap().author, Author::User);
    for _ in 0..199 {
        assert_eq!(back.undo_step().unwrap().author, Author::User);
        back.undo().unwrap();
    }
    assert!(!back.can_undo());
    // A crash between commands leaves an open batch in the journal.
    session.record(&Entry::BeginBatch).unwrap();
    for _ in 0..3 {
        session
            .record(&Entry::Apply {
                cmd: add(),
                merge: None,
                author: Author::Agent,
                batch: Some(999),
            })
            .unwrap();
    }
    let mut back = history::replay(session.dir(), Replay::Full).unwrap();
    let steps = back.move_history(false, HistoryScope::Batch, true).unwrap();
    assert_eq!(steps.len(), 3);
    assert!(
        steps
            .iter()
            .all(|s| s.author == Author::Agent && s.batch == 999)
    );
    assert_eq!(back.undo_step().unwrap().author, Author::User);
    session.close();
}

fn rich_doc() -> Document {
    let mut doc = Document::new(300, 200, Some(Color::WHITE)).unwrap();
    doc.layers[0].set_pixel(5, 5, [0.25, 0.5, 0.125, 0.75]);
    doc.layers[0].props.locks = Locks {
        alpha: true,
        ..Locks::default()
    };
    let mut pen = Layer::new(7, "pen");
    pen.foreign = Some(Foreign {
        kind: VectorKind::Linework,
        tag: *b"liwk",
        blocks: vec![RawBlock {
            tag: *b"liwk",
            data: std::sync::Arc::from(&[1u8, 2, 3][..]),
        }],
    });
    let mut f = Layer::folder(9, "F", vec![pen]);
    f.mask = Some(sumi_core::LayerMask::new());
    if let Some(m) = f.mask.as_mut() {
        m.hide_mut()
            .tiles
            .insert((0, 0), vec![0.3; 256 * 256].into_boxed_slice());
    }
    doc.layers.push(f);
    doc.set_next_id(20);
    doc
}

#[test]
fn snapshots_are_exact() {
    let doc = rich_doc();
    let back = snapshot::decode(&snapshot::encode(&doc).unwrap()).unwrap();
    assert_eq!(back.next_id(), 20);
    assert_eq!(back.layers.len(), 2);
    assert_eq!(back.layers[0].tiles, doc.layers[0].tiles);
    assert_eq!(back.layers[0].props, doc.layers[0].props);
    assert_eq!(back.layers[1].mask, doc.layers[1].mask);
    assert_eq!(
        back.layers[1].children()[0].foreign,
        doc.layers[1].children()[0].foreign
    );
    assert_eq!(back.render_rgba8(), doc.render_rgba8());
}

#[test]
fn the_base_snapshot_is_written_as_encode_makes_it() {
    // the session streams the snapshot into its file; the bytes must be
    // the ones `encode` returns
    let root = temp_root("streamed-base");
    let doc = rich_doc();
    let mut s = Session::start(&root, &doc, None).unwrap();
    assert!(s.wait().is_none());
    let written = std::fs::read(s.dir().join("base.snap")).unwrap();
    assert_eq!(written, snapshot::encode(&doc).unwrap());
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

fn stroke(layer: u32, x: f32) -> Command {
    Command::Stroke {
        layer,
        brush: BrushParams {
            size: 12.0,
            color: Color([200, 30, 60]),
            ..ToolKind::Watercolor.preset()
        },
        points: (0..30)
            .map(|i| StrokePoint {
                x: x + i as f32 * 6.0,
                y: 50.0 + (i as f32 * 0.4).sin() * 30.0,
                pressure: 0.4 + 0.02 * i as f32,
                tip_angle: None,
            })
            .collect(),
        target: Target::Pixels,
        symmetry: None,
    }
}

/// Run edits through an editor and a session the way the app does.
fn edit(ed: &mut Editor, s: &mut Session, e: Entry) {
    match e.clone() {
        Entry::Apply { cmd, merge, .. } => {
            match merge {
                Some(k) => ed.apply_merging(cmd, k).unwrap(),
                None => ed.apply(cmd).unwrap(),
            };
        }
        Entry::Undo => {
            ed.undo().unwrap();
        }
        Entry::Redo => {
            ed.redo().unwrap();
        }
        Entry::Saved { .. } | Entry::Moved { .. } => {}
        Entry::ClearRedo => ed.clear_redo(),
        Entry::RestoreRedo => ed.restore_redo(),
        Entry::BeginBatch => ed.begin_history_batch(),
        Entry::EndBatch => ed.end_history_batch(),
    }
    s.record(&e).unwrap();
}

fn same(a: &Editor, b: &Editor) {
    assert_eq!(a.document().render_rgba8(), b.document().render_rgba8());
    assert_eq!(a.document().layer_infos(), b.document().layer_infos());
    assert_eq!(a.document().next_id(), b.document().next_id());
    assert_eq!(a.undo_label(), b.undo_label());
    assert_eq!(a.redo_label(), b.redo_label());
}

#[test]
fn a_crashed_session_is_replayed_exactly() {
    let root = temp_root("crash");
    let doc = rich_doc();
    let base_layer = doc.layers[0].id;
    let mut ed = Editor::new(doc.clone());
    let mut s = Session::start(&root, &doc, None).unwrap();
    let apply = |cmd| Entry::Apply {
        cmd,
        merge: None,
        author: Default::default(),
        batch: None,
    };
    edit(&mut ed, &mut s, apply(stroke(base_layer, 20.0)));
    edit(
        &mut ed,
        &mut s,
        apply(Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        }),
    );
    let new_layer = ed.document().layers.last().unwrap().id;
    edit(&mut ed, &mut s, apply(stroke(new_layer, 60.0)));
    edit(&mut ed, &mut s, Entry::Undo);
    edit(&mut ed, &mut s, Entry::Redo);
    edit(&mut ed, &mut s, Entry::Undo);
    for o in [0.8f32, 0.6, 0.4] {
        edit(
            &mut ed,
            &mut s,
            Entry::Apply {
                cmd: Command::SetLayer {
                    layer: new_layer,
                    name: None,
                    opacity: Some(o),
                    visible: None,
                    blend: None,
                    clipping: None,
                    pass_through: None,
                    locks: None,
                    selection_source: None,
                },
                merge: Some(42),
                author: Default::default(),
                batch: None,
            },
        );
    }
    edit(&mut ed, &mut s, apply(stroke(base_layer, 120.0)));
    s.wait();
    // the program "crashes": the session is dropped without closing
    let dir = s.dir().to_path_buf();
    drop(s);
    let found = history::list(&root);
    assert_eq!(found.len(), 1);
    assert!(found[0].crashed && !found[0].alive && found[0].entries == 10);
    let back = history::replay(&dir, Replay::Full).unwrap();
    same(&back, &ed);
    // the recovered history works like the original
    let mut a = back;
    let mut b = ed;
    a.undo().unwrap();
    b.undo().unwrap();
    same(&a, &b);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn checkpoints_shorten_recovery_and_saves_bring_history_back() {
    let root = temp_root("checkpoint");
    let doc = Document::new(200, 120, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    let mut ed = Editor::new(doc.clone());
    let mut s = Session::start(&root, &doc, None).unwrap();
    edit(
        &mut ed,
        &mut s,
        Entry::Apply {
            cmd: stroke(id, 10.0),
            merge: None,
            author: Default::default(),
            batch: None,
        },
    );
    s.checkpoint(ed.document());
    s.wait();
    edit(
        &mut ed,
        &mut s,
        Entry::Apply {
            cmd: stroke(id, 50.0),
            merge: None,
            author: Default::default(),
            batch: None,
        },
    );
    // save: the file and the journal line that matches it
    let file: PathBuf = root.join("pic.sai2");
    sumi_format::save(ed.document(), &file).unwrap();
    s.saved(&file).unwrap();
    let saved_render = ed.document().render_rgba8();
    edit(
        &mut ed,
        &mut s,
        Entry::Apply {
            cmd: stroke(id, 90.0),
            merge: None,
            author: Default::default(),
            batch: None,
        },
    );
    let dir = s.dir().to_path_buf();
    s.close();
    let fast = history::replay(&dir, Replay::Fast).unwrap();
    assert_eq!(fast.document().render_rgba8(), ed.document().render_rgba8());
    let info = history::list(&root);
    assert!(info[0].closed && !info[0].crashed);
    assert_eq!(info[0].file.as_deref(), Some(file.as_path()));
    // opening the file again finds its history up to that save
    let (found, n) = history::find_saved(&root, &file).unwrap();
    assert_eq!(found.dir, dir);
    let at_save = history::replay(&dir, Replay::Upto(n)).unwrap();
    assert_eq!(at_save.document().render_rgba8(), saved_render);
    assert_eq!(at_save.undo_label(), Some("stroke"));
    // retention: nothing is old yet; with zero retention it is deleted
    assert_eq!(
        history::prune(&root, Duration::from_secs(3600), Duration::from_secs(3600)),
        0
    );
    assert_eq!(history::prune(&root, Duration::ZERO, Duration::ZERO), 1);
    assert!(history::list(&root).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reopened_rename_keeps_undo_replayable_after_crash() {
    let root = temp_root("reopen-rename");
    let old = root.join("a.sai2");
    let new = root.join("b.sai2");
    let doc = Document::new(32, 32, None).unwrap();
    let mut s = Session::start(&root, &doc, None).unwrap();
    let mut ed = Editor::new(doc);
    let add = Entry::Apply {
        cmd: Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        },
        merge: None,
        author: Default::default(),
        batch: None,
    };
    edit(&mut ed, &mut s, add.clone());
    sumi_format::save(ed.document(), &old).unwrap();
    s.saved(&old).unwrap();
    let dir = s.dir().to_owned();
    s.close();
    std::fs::rename(&old, &new).unwrap();
    assert_eq!(history::moved(&root, &old, &new), 1);

    let (info, _, mode) = history::find_saved_for_reopen(&root, &new).unwrap();
    let mut ed = history::replay(&info.dir, mode).unwrap();
    let mut s = if mode == Replay::Full {
        Session::resume(&info.dir).unwrap()
    } else {
        Session::start(&root, ed.document(), Some(&new)).unwrap()
    };
    edit(&mut ed, &mut s, Entry::Undo);
    edit(&mut ed, &mut s, add);
    s.wait();
    let crashed = s.dir().to_owned();
    drop(s);
    same(&ed, &history::replay(&crashed, Replay::Full).unwrap());
    assert_eq!(crashed, dir);
    let (_, _, mode) = history::find_saved_for_reopen(&root, &new).unwrap();
    assert_eq!(mode, Replay::Upto(2));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_running_session_is_alive_and_cannot_be_deleted() {
    let root = temp_root("alive");
    let doc = Document::new(64, 64, None).unwrap();
    let mut s = Session::start(&root, &doc, Some(Path::new("C:/x.sai2"))).unwrap();
    s.wait();
    let info = history::list(&root);
    assert!(info[0].alive && !info[0].crashed);
    assert!(history::delete(&info[0]).is_err());
    assert_eq!(history::prune(&root, Duration::ZERO, Duration::ZERO), 0);
    s.close();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn undo_history_spilled_to_the_session_file_comes_back() {
    let root = temp_root("spill");
    let doc = Document::new(300, 200, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    let s = Session::start(&root, &doc, None).unwrap();
    let mut ed = Editor::new(doc);
    ed.set_spill(Box::new(s.spill_file().unwrap()), 0);
    let mut renders = vec![ed.document().render_rgba8()];
    for x in [10.0, 40.0, 70.0, 100.0] {
        ed.apply(stroke(id, x)).unwrap();
        renders.push(ed.document().render_rgba8());
    }
    // the first stroke's record holds no pixels (the layer was empty), the
    // newest stays in memory: the two in between were spilled
    assert_eq!(ed.spilled_steps(), 2);
    // elsewhere the name goes at once and the open file stays
    assert_eq!(s.dir().join("spill.bin").exists(), cfg!(windows));
    for want in renders.iter().rev().skip(1) {
        ed.undo().unwrap();
        assert_eq!(&ed.document().render_rgba8(), want);
    }
    for want in renders.iter().skip(1) {
        ed.redo().unwrap();
        assert_eq!(&ed.document().render_rgba8(), want);
    }
    let dir = s.dir().to_path_buf();
    drop(ed); // closes the spill file
    s.close();
    assert!(!dir.join("spill.bin").exists(), "deleted when closed");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn pruning_never_touches_folders_sumi_did_not_make() {
    // The user can choose the history location, so the root may hold
    // folders of their own next to the sessions.
    let root = temp_root("foreign");
    let art = root.join("Art");
    std::fs::create_dir_all(&art).unwrap();
    std::fs::write(art.join("painting.sai2"), b"mine").unwrap();
    std::fs::create_dir_all(root.join("Empty")).unwrap();
    // looks like a session by name, but holds a file sumi never writes
    let lookalike = root.join("1700000000000-42");
    std::fs::create_dir_all(&lookalike).unwrap();
    std::fs::write(lookalike.join("lock"), b"").unwrap();
    std::fs::write(lookalike.join("notes.txt"), b"mine").unwrap();
    // a session that crashed before its snapshot: removed as before
    let crashed = root.join("1700000000000-43");
    std::fs::create_dir_all(&crashed).unwrap();
    std::fs::write(crashed.join("lock"), b"").unwrap();
    std::fs::write(crashed.join("meta.json"), b"{}").unwrap();
    // "older than zero" needs at least a millisecond to have passed
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(history::prune(&root, Duration::ZERO, Duration::ZERO), 1);
    assert!(!crashed.exists());
    assert!(art.join("painting.sai2").exists() && !art.join("lock").exists());
    assert!(root.join("Empty").exists() && !root.join("Empty").join("lock").exists());
    assert!(lookalike.join("notes.txt").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn perspective_grid_journal_and_checkpoint_recover_with_undo() {
    let root = temp_root("perspective-grid");
    let doc = Document::new(80, 60, None).unwrap();
    let mut ed = Editor::new(doc.clone());
    let mut session = Session::start(&root, &doc, None).unwrap();
    let entry = |cmd, merge| Entry::Apply {
        cmd,
        merge,
        author: Default::default(),
        batch: None,
    };
    edit(
        &mut ed,
        &mut session,
        entry(
            Command::AddGridLayer {
                name: None,
                above: None,
                parent: None,
                points: 3,
                grid: None,
            },
            None,
        ),
    );
    let layer = ed.document().layers[1].id;
    let initial = ed
        .document()
        .layer(layer)
        .unwrap()
        .grid
        .as_deref()
        .unwrap()
        .clone();
    for dx in [2.0, 4.0] {
        edit(
            &mut ed,
            &mut session,
            entry(
                Command::SetGrid {
                    layer,
                    grid: initial.translated(dx, 3.0).unwrap(),
                },
                Some(71),
            ),
        );
    }
    session.wait();
    let mut back = history::replay(session.dir(), Replay::Full).unwrap();
    same(&ed, &back);
    assert_eq!(
        back.document().layer(layer).unwrap().grid,
        ed.document().layer(layer).unwrap().grid
    );
    back.undo().unwrap();
    assert_eq!(
        back.document().layer(layer).unwrap().grid.as_deref(),
        Some(&initial)
    );
    back.undo().unwrap();
    assert!(back.document().layer(layer).is_err());
    back.redo().unwrap();
    back.redo().unwrap();
    same(&ed, &back);
    let snapshot = snapshot::decode(&snapshot::encode(ed.document()).unwrap()).unwrap();
    assert_eq!(snapshot.layer_infos(), ed.document().layer_infos());
    session.close();
}

#[test]
fn legacy_id_one_replays_across_resume_and_checkpoint() {
    use serde_json::json;
    let root = temp_root("legacy-layer-id");
    let mut old = Document::new(8, 8, None).unwrap();
    old.layers[0].id = 1;
    let original = old.layers[0].id;
    let extra = original + 1;
    old.set_next_id(extra);
    old.layers[0].set_pixel(1, 2, [0., 1., 0., 1.]);
    let mut session = Session::start(&root, &old, None).unwrap();
    let apply = |cmd| Entry::Apply {
        cmd: serde_json::from_value(cmd).unwrap(),
        merge: None,
        author: Default::default(),
        batch: None,
    };
    session
        .record(&apply(
            json!({"op":"add_layer","name":"extra","above":original}),
        ))
        .unwrap();
    session
        .record(&apply(
            json!({"op":"fill","layer":extra,"color":"#ff0000","opacity":1.0}),
        ))
        .unwrap();
    session
        .record(&apply(
            json!({"op":"set_layer","layer":extra,"name":"from old log"}),
        ))
        .unwrap();
    let dir = session.dir().to_owned();
    session.close();
    std::fs::write(dir.join("meta.json"), r#"{"created":0}"#).unwrap();
    let mut ed = history::replay(&dir, Replay::Full).unwrap();
    assert_eq!(ed.document().layers[0].id, original);
    assert_eq!(
        ed.document().layer(extra).unwrap().props.name,
        "from old log"
    );
    ed.undo().unwrap();
    assert_eq!(ed.document().layer(extra).unwrap().props.name, "extra");
    ed.redo().unwrap();
    let mut resumed = Session::resume(&dir).unwrap();
    let cmd = json!({"op":"set_layer","layer":original,"name":"from new log"});
    resumed.record(&apply(cmd.clone())).unwrap();
    ed.apply(serde_json::from_value(cmd).unwrap()).unwrap();
    resumed.checkpoint(ed.document());
    resumed.wait();
    for mode in [Replay::Full, Replay::Fast] {
        let doc = history::replay(&dir, mode).unwrap();
        assert_eq!(
            doc.document().layer(original).unwrap().props.name,
            "from new log"
        );
        assert_eq!(
            doc.document().layer(original).unwrap().pixel(1, 2),
            [0., 1., 0., 1.]
        );
        assert_eq!(
            doc.document().layer(extra).unwrap().pixel(1, 2),
            [1., 0., 0., 1.]
        );
        let reopened =
            sumi_format::load_bytes(&sumi_format::save_bytes(doc.document()).unwrap()).unwrap();
        assert!(
            reopened.warnings.is_empty(),
            "the file must already have legal IDs"
        );
        assert!(reopened.doc.walk().iter().all(|l| l.id >= 2));
        assert_eq!(reopened.doc.layers[0].props.name, "from new log");
        assert_eq!(reopened.doc.layers[0].pixel(1, 2), [0., 1., 0., 1.]);
        assert_eq!(
            reopened.doc.layer(extra).unwrap().pixel(1, 2),
            [1., 0., 0., 1.]
        );
        assert_eq!(
            reopened.doc.layer(extra).unwrap().props.name,
            "from old log"
        );
    }
    // A fast recovery from the new checkpoint is self-contained, even for
    // a session that originally used the legacy allocator.
    std::fs::remove_file(dir.join("base.snap")).unwrap();
    let surviving = history::replay(&dir, Replay::Fast).unwrap();
    assert_eq!(
        surviving.document().layer(original).unwrap().props.name,
        "from new log"
    );
    resumed.close();
}

/// A session recorded by the released sumi 1.1.0 (its own `sumi-mcp.exe`,
/// scripted: airbrush, pen, watercolor and eraser strokes, a grouped call,
/// undo and redo, a rolled-back call, a layer property change, two saves;
/// local paths replaced). Replaying it now must give what 1.1.0 saved at
/// the end. A deliberate change to what a brush paints breaks this on
/// purpose: old recovery records then replay differently, so record the
/// fixture again with the new release and say so in the changelog.
#[test]
fn a_session_recorded_by_1_1_0_replays_to_what_it_saved() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/history-1.1.0");
    let mut ed = history::replay(&fixture.join("session"), Replay::Full).unwrap();
    let saved = sumi_format::load(&fixture.join("final.sai2")).unwrap().doc;
    let doc = ed.document();
    assert_eq!((doc.width, doc.height), (saved.width, saved.height));
    let names = |d: &Document| {
        d.walk()
            .iter()
            .map(|l| (l.id, l.props.name.clone(), l.props.blend, l.props.opacity))
            .collect::<Vec<_>>()
    };
    assert_eq!(names(doc), names(&saved));
    let (a, b) = (doc.render_rgba8(), saved.render_rgba8());
    let worst = a.iter().zip(&b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
    assert!(worst <= 1, "replayed pixels differ by up to {worst}");
    // Reopening the file may use this history: it gives the same drawing,
    // although 1.1.0 packed the bytes of the file in another way.
    assert!(sumi_format::saves_as(
        doc,
        &fixture.join("final.sai2"),
        &saved
    ));
    // The history came back too: all the way back and forward again.
    let mut steps = 0;
    while ed.can_undo() {
        ed.undo().unwrap();
        steps += 1;
    }
    assert_eq!(ed.document().walk().len(), 1);
    for _ in 0..steps {
        ed.redo().unwrap();
    }
    assert_eq!(ed.document().render_rgba8(), a);
}

/// A file can come from a version whose rules differ from today's. Replaying
/// its session then gives the right layers with another picture, which must
/// not take the place of what the user saved.
#[test]
fn a_replay_counts_only_when_it_gives_the_saved_drawing() {
    let root = temp_root("saves-as");
    let path = root.join("pic.sai2");
    let mut ed = Editor::new(rich_doc());
    let id = ed.document().layers[0].id;
    ed.apply(stroke(id, 50.0)).unwrap();
    sumi_format::save(ed.document(), &path).unwrap();
    let loaded = sumi_format::load(&path).unwrap().doc;
    assert!(sumi_format::saves_as(ed.document(), &path, &loaded));
    // the same after another program version has packed the file differently
    let other = root.join("missing.sai2");
    assert!(sumi_format::saves_as(ed.document(), &other, &loaded));

    let differs = |change: &dyn Fn(&mut Document)| {
        let mut doc = ed.document().clone();
        change(&mut doc);
        !sumi_format::saves_as(&doc, &path, &loaded)
    };
    assert!(differs(&|d| d.layers[0].set_pixel(5, 5, [0.5; 4])));
    assert!(differs(&|d| d.layers[0].props.name.push('x')));
    // also what cannot be seen in the picture now: a layer in a hidden state
    assert!(differs(
        &|d| d.layers.last_mut().unwrap().props.visible ^= true
    ));
    let _ = std::fs::remove_dir_all(&root);
}

/// The other side: an ordinary drawing with every kind of layer keeps its
/// undo history when it is opened again, and again after more edits. Were the
/// comparison ever too strict, the history would be lost without a message.
#[test]
fn every_kind_of_layer_keeps_its_history_when_reopened() {
    use serde_json::json;
    use sumi_core::Outcome;
    let root = temp_root("reopen-everything");
    let path = root.join("pic.sai2");
    let mut doc = Document::new(300, 200, Some(Color::WHITE)).unwrap();
    for round in 0..3 {
        let mut s = Session::start(&root, &doc, None).unwrap();
        let mut ed = Editor::new(doc);
        ed.start_recording();
        let mut apply = |v: serde_json::Value| {
            let label = v.to_string();
            match ed.apply(serde_json::from_value(v).unwrap()) {
                Ok(Outcome::LayerAdded { layer }) => layer,
                Ok(_) => 0,
                Err(e) => panic!("{label}: {e}"),
            }
        };
        let paint = apply(json!({"op":"add_layer"}));
        apply(serde_json::to_value(stroke(paint, 40.0 + round as f32)).unwrap());
        apply(json!({"op":"add_mask","layer":paint,"init":"reveal_all"}));
        apply(json!({"op":"stroke","layer":paint,"target":"mask",
            "brush":{"tool":"airbrush","size":40,"color":"#000000"},
            "points":[{"x":60,"y":40,"pressure":0.4},{"x":160,"y":90,"pressure":0.9}]}));
        apply(json!({"op":"set_layer","layer":paint,"opacity":0.37,"blend":"multiply"}));
        let pen = apply(json!({"op":"add_pen_layer"}));
        apply(
            json!({"op":"pen_path","layer":pen,"curve":"bezier","style":{"size":7.3},
            "nodes":[{"x":3.3,"y":6,"pressure":0.2},{"x":120.7,"y":100},{"x":350,"y":-40}]}),
        );
        apply(json!({"op":"rotate_layer_90","layer":pen,"clockwise":true}));
        apply(json!({"op":"transform_layer","layer":pen,"scale_x":0.83,"rotate_degrees":7}));
        apply(json!({"op":"add_text_layer","text":"Ab 字","x":20.5,"y":30.25}));
        let shape = apply(json!({"op":"add_shape_layer"}));
        apply(json!({"op":"add_figure","layer":shape,"kind":"ellipse",
            "rect":[30,20,180.5,150.25],"color":"#3070c0"}));
        apply(json!({"op":"group_layers","layers":[pen, shape]}));
        apply(json!({"op":"select_ellipse","x0":20,"y0":20,"x1":200.5,"y1":160}));
        apply(json!({"op":"transform_layer","layer":paint,"translate_x":3.5,"scale_y":1.1}));
        for e in ed.take_recording() {
            s.record(&e.into()).unwrap();
        }
        sumi_format::save(ed.document(), &path).unwrap();
        s.saved(&path).unwrap();
        s.close();
        let loaded = sumi_format::load(&path).unwrap().doc;
        let (info, _, how) = history::find_saved_for_reopen(&root, &path).unwrap();
        let back = history::replay(&info.dir, how).unwrap();
        assert!(back.can_undo());
        assert!(
            sumi_format::saves_as(back.document(), &path, &loaded),
            "round {round}: the history would be dropped"
        );
        doc = loaded;
    }
    let _ = std::fs::remove_dir_all(&root);
}
