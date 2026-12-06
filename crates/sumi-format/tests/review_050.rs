use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use sumi_core::{Command, Document, Editor, Layer, RawBlock};
use sumi_format::history::{self, Entry, Replay, Session};

struct ReviewDir(PathBuf);
impl ReviewDir {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("review-050-{label}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for ReviewDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn apply(cmd: Command) -> Entry {
    Entry::Apply {
        cmd,
        merge: None,
        author: Default::default(),
        batch: None,
    }
}

fn reopen(doc: &Document) -> Document {
    sumi_format::load_bytes(&sumi_format::save_bytes(doc).unwrap())
        .unwrap()
        .doc
}

#[test]
fn review_document_block_survives_layer_add_reopen_delete() {
    let mut doc = Document::new(8, 8, None).unwrap();
    let original = vec![(
        RawBlock {
            tag: *b"xtra",
            data: [1, 2, 3, 4].into(),
        },
        3,
    )];
    doc.file_extra.blocks = original.clone();
    let mut ed = Editor::new(reopen(&doc));
    assert_eq!(ed.document().file_extra.blocks, original);
    ed.apply(Command::AddLayer {
        name: Some("temporary".into()),
        above: None,
        parent: None,
    })
    .unwrap();
    let mut ed = Editor::new(reopen(ed.document()));
    let added = ed
        .document()
        .walk()
        .into_iter()
        .find(|l| l.props.name == "temporary")
        .unwrap()
        .id;
    ed.apply(Command::DeleteLayer { layer: added }).unwrap();
    assert_eq!(
        reopen(ed.document()).file_extra.blocks,
        original,
        "lost document-level block"
    );
}

#[test]
fn writing_a_preexisting_collision_keeps_each_blocks_owner() {
    let mut doc = Document::new(8, 8, None).unwrap();
    let layer = &mut doc.layers[0];
    let raw = |tag| RawBlock {
        tag,
        data: [9, 8, 7, 6].into(),
    };
    let document_block = (raw(*b"xdoc"), layer.id);
    let layer_block = raw(*b"xlay");
    layer.file_extra.blocks.push(layer_block.clone());
    let mask = layer.mask.get_or_insert_with(Default::default);
    mask.hide_mut().set(2, 2, 1.0);
    doc.file_extra.blocks.push(document_block.clone());
    let back = reopen(&doc);
    let layer = &back.layers[0];
    assert_ne!(layer.id, document_block.1);
    assert_eq!(back.file_extra.blocks, [document_block]);
    assert_eq!(layer.file_extra.blocks, [layer_block]);
    assert_eq!(layer.mask.as_ref().unwrap().hide.get(2, 2), 1.0);
}

#[test]
fn imported_mask_block_id_remains_reserved_after_snapshot() {
    let mut doc = Document::new(8, 8, None).unwrap();
    doc.layers[0].mask = Some(Default::default());
    let doc = reopen(&doc);
    let mask_id = doc.file_extra.mask_ids[0];
    let mut back =
        sumi_format::snapshot::decode(&sumi_format::snapshot::encode(&doc).unwrap()).unwrap();
    assert_eq!(back.file_extra.mask_ids, [mask_id]);
    back.set_next_id(mask_id);
    assert_ne!(back.alloc_id(), mask_id);
}

#[test]
fn review_legacy_full_replay_preserves_generated_layer_names() {
    let root = ReviewDir::new("names");
    let mut old = Document::new(8, 8, None).unwrap();
    old.layers[0].id = 1;
    old.set_next_id(2);
    let mut session = Session::start(&root.0, &old, None).unwrap();
    session.wait();
    session
        .record(&apply(Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        }))
        .unwrap();
    let dir = session.dir().to_owned();
    session.close();
    old.layers.push(Layer::new(2, "图层2"));
    old.set_next_id(3);
    fs::write(dir.join("meta.json"), br#"{"created":0}"#).unwrap();
    fs::write(dir.join("checkpoint.json"), br#"{"entries":1}"#).unwrap();
    fs::write(
        dir.join("checkpoint.snap"),
        sumi_format::snapshot::encode(&old).unwrap(),
    )
    .unwrap();
    let fast = history::replay(&dir, Replay::Fast).unwrap();
    let full = history::replay(&dir, Replay::Full).unwrap();
    assert_eq!(fast.document().layers[1].props.name, "图层2");
    assert_eq!(
        full.document().layers[1].props.name,
        fast.document().layers[1].props.name
    );
}

#[test]
fn review_resume_preserves_complete_entries_after_a_corrupt_middle_line() {
    let root = ReviewDir::new("middle");
    let doc = Document::new(8, 8, None).unwrap();
    let mut session = Session::start(&root.0, &doc, None).unwrap();
    session.wait();
    let path = session.dir().join("journal.jsonl");
    drop(session); // no clean-shutdown marker
    let original = b"{\"e\":\"apply\",\"cmd\":{\"op\":\"add_layer\",\"name\":\"first\"}}\n\xff\n{\"e\":\"apply\",\"cmd\":{\"op\":\"add_layer\",\"name\":\"last\"}}\n";
    fs::write(&path, original).unwrap();
    let error = Session::resume_crashed(path.parent().unwrap())
        .err()
        .unwrap();
    assert!(error.to_string().contains("line 2"), "{error}");
    assert_eq!(
        fs::read(path).unwrap(),
        original,
        "resume modified a journal with interior corruption"
    );
}

// A 0.4.x base with A=1, and a 0.4.x checkpoint taken after adding B=2.
fn legacy_checkpoint(root: &ReviewDir) -> PathBuf {
    let mut base = Document::new(8, 8, None).unwrap();
    base.layers[0] = Layer::new(1, "A");
    base.set_next_id(2);
    let mut session = Session::start(&root.0, &base, None).unwrap();
    session.wait();
    session
        .record(&apply(Command::AddLayer {
            name: Some("B".into()),
            above: None,
            parent: None,
        }))
        .unwrap();
    let dir = session.dir().to_owned();
    drop(session);
    base.layers.push(Layer::new(2, "B"));
    base.set_next_id(3);
    fs::write(dir.join("meta.json"), br#"{"created":0}"#).unwrap();
    fs::write(dir.join("checkpoint.json"), br#"{"entries":1}"#).unwrap();
    fs::write(
        dir.join("checkpoint.snap"),
        sumi_format::snapshot::encode(&base).unwrap(),
    )
    .unwrap();
    dir
}

#[test]
fn review_interrupted_checkpoint_does_not_reapply_migration_and_suffix() {
    let root = ReviewDir::new("checkpoint-generation");
    let dir = legacy_checkpoint(&root);
    let mut ed = history::replay(&dir, Replay::Full).unwrap();
    let mut session = Session::resume_crashed(&dir).unwrap();
    let cmd = Command::AddLayer {
        name: Some("C".into()),
        above: None,
        parent: None,
    };
    ed.apply(cmd.clone()).unwrap();
    session.record(&apply(cmd)).unwrap();
    let old_info = fs::read(dir.join("checkpoint.json")).unwrap();
    session.checkpoint(ed.document());
    session.wait();
    drop(session);
    // The new snapshot has reached disk while the old sidecar is still there.
    fs::write(dir.join("checkpoint.json"), old_info).unwrap();
    let full = history::replay(&dir, Replay::Full).unwrap();
    let fast = history::replay(&dir, Replay::Fast).unwrap();
    assert_eq!(
        fast.document().layers.len(),
        full.document().layers.len(),
        "recovered layer count"
    );
    assert_eq!(fast.document().layer_infos(), full.document().layer_infos());
}

#[test]
fn review_surviving_legacy_checkpoint_keeps_resumed_layer_mapping() {
    let root = ReviewDir::new("checkpoint-without-base");
    let dir = legacy_checkpoint(&root);
    let mut ed = history::replay(&dir, Replay::Full).unwrap();
    let a = ed.document().layers[0].id;
    assert_eq!(a, 1, "the legacy layer keeps its recorded ID");
    assert_eq!(ed.document().layer(a).unwrap().props.name, "A");
    let mut session = Session::resume_crashed(&dir).unwrap();
    let cmd =
        serde_json::from_value(serde_json::json!({"op":"set_layer","layer":a,"name":"edited A"}))
            .unwrap();
    session.record(&apply(cmd)).unwrap();
    drop(session);
    ed = history::replay(&dir, Replay::Full).unwrap();
    fs::remove_file(dir.join("base.snap")).unwrap();
    let fast = history::replay(&dir, Replay::Fast).unwrap();
    assert_eq!(
        fast.document().layers[0].props.name,
        ed.document().layers[0].props.name
    );
}
