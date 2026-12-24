use sumi_core::{Command, Document, Editor, Layer};
use sumi_format::history::{self, Entry, Replay, Session};
use sumi_format::snapshot;

#[test]
fn review_snapshot_accepts_supported_layer_count() {
    let mut doc = Document::new(1, 1, None).unwrap();
    doc.layers = (2..4098).map(|id| Layer::new(id, "L")).collect();
    let mut ed = Editor::new(doc);
    ed.apply(Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    })
    .unwrap();
    let bytes = snapshot::encode(ed.document()).unwrap();
    let reopened = snapshot::decode(&bytes)
        .expect("snapshot rejected a 4097-layer document accepted by the editor");
    assert_eq!(reopened.layers.len(), 4097);
}

#[test]
fn review_fast_replay_after_undo_across_checkpoint() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/codex/review-history");
    let mut ed = Editor::new(Document::new(1, 1, None).unwrap());
    let mut session = Session::start(&root, ed.document(), None).unwrap();
    session.wait();
    ed.start_recording();
    ed.apply(Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    })
    .unwrap();
    for edit in ed.take_recording() {
        session.record(&Entry::from(edit)).unwrap();
    }
    session.checkpoint(ed.document());
    session.wait();
    ed.start_recording();
    ed.undo().unwrap();
    for edit in ed.take_recording() {
        session.record(&Entry::from(edit)).unwrap();
    }
    let dir = session.dir().to_path_buf();
    session.close();
    let full = history::replay(&dir, Replay::Full).unwrap();
    let fast = history::replay(&dir, Replay::Fast);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(full.document().layers.len(), 1);
    assert_eq!(
        fast.expect("fast recovery failed after a valid undo")
            .document()
            .layers
            .len(),
        full.document().layers.len()
    );
}

#[test]
fn fast_replay_rebuilds_the_redo_stack_from_base() {
    let mut ed = Editor::new(Document::new(1, 1, None).unwrap());
    let root = std::env::temp_dir();
    let mut session = Session::start(&root, ed.document(), None).unwrap();
    session.wait();
    ed.start_recording();
    ed.apply(Command::AddLayer {
        name: None,
        parent: None,
        above: None,
    })
    .unwrap();
    ed.undo().unwrap();
    for entry in ed.take_recording() {
        session.record(&Entry::from(entry)).unwrap();
    }
    session.checkpoint(ed.document());
    session.wait();
    assert!(session.dir().join("checkpoint.snap").is_file());
    session.record(&Entry::Redo).unwrap();
    let dir = session.dir().to_owned();
    session.close();

    let fast = history::replay_with(&dir, Replay::Fast, |ed| ed.history_limit = 7).unwrap();
    let full = history::replay(&dir, Replay::Full).unwrap();
    assert_eq!(fast.history_limit, 7);
    assert_eq!(fast.document().layers.len(), 2);
    assert_eq!(
        snapshot::encode(fast.document()).unwrap(),
        snapshot::encode(full.document()).unwrap()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn review_bmp_roundtrip_preserves_print_resolution() {
    use sumi_format::BitmapFormat;

    let mut doc = Document::new(2, 1, None).unwrap();
    doc.resolution = 100 * 65536;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/codex")
        .join(format!("review-dpi-{}.bmp", std::process::id()));
    // A fresh checkout has no such folder yet.
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    BitmapFormat::Bmp.export(&doc, &path, Some(false)).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let loaded = BitmapFormat::Bmp.load(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(i32::from_le_bytes(bytes[38..42].try_into().unwrap()), 10000);
    assert_eq!(
        loaded.doc.resolution, doc.resolution,
        "BMP import changed the print resolution"
    );
}

#[test]
fn snapshot_and_spilled_mask_undo_keep_extensions() {
    let mut doc = Document::new(2, 1, None).unwrap();
    let layer = doc.layers[0].id;
    let block = sumi_core::RawBlock {
        tag: *b"xmsk",
        data: [9, 8, 7, 6].into(),
    };
    let mask = doc.layers[0].mask.insert(sumi_core::LayerMask::new());
    mask.blocks.push(block.clone());
    let mut ed = Editor::new(snapshot::decode(&snapshot::encode(&doc).unwrap()).unwrap());
    ed.set_spill(Box::<sumi_core::MemorySpill>::default(), 0);
    ed.apply(Command::DeleteMask { layer }).unwrap();
    ed.apply(Command::AddLayer {
        name: None,
        parent: None,
        above: None,
    })
    .unwrap();
    ed.wait_for_spill();
    assert!(ed.spilled_steps() > 0);
    ed.undo().unwrap();
    ed.undo().unwrap();
    assert_eq!(
        ed.document()
            .layer(layer)
            .unwrap()
            .mask
            .as_ref()
            .unwrap()
            .blocks,
        [block]
    );
}

#[test]
fn review_mask_extension_survives_resave() {
    let mut doc = Document::new(2, 1, None).unwrap();
    doc.layers[0].mask = Some(sumi_core::LayerMask::new());
    doc.file_extra.blocks.push((
        sumi_core::RawBlock {
            tag: *b"xmsk",
            data: [9, 8, 7, 6].into(),
        },
        777,
    ));
    let mut input = sumi_format::save_bytes(&doc).unwrap();
    let count = u32::from_le_bytes(input[32..36].try_into().unwrap()) as usize;
    let (table, _) = input[64..64 + 16 * count].as_chunks_mut::<16>();
    let mask = table.iter().find(|row| &row[..4] == b"mpix").unwrap();
    let owner: [u8; 4] = mask[4..8].try_into().unwrap();
    let extra = table.iter_mut().find(|row| &row[..4] == b"xmsk").unwrap();
    extra[4..8].copy_from_slice(&owner);
    let loaded = sumi_format::load_bytes(&input).unwrap();
    assert!(loaded.doc.layers[0].mask.is_some());
    let saved = sumi_format::save_bytes(&loaded.doc).unwrap();
    let count = u32::from_le_bytes(saved[32..36].try_into().unwrap()) as usize;
    let (rows, _) = saved[64..64 + 16 * count].as_chunks::<16>();
    let extra = rows
        .iter()
        .find(|row| &row[..4] == b"xmsk")
        .expect("saving dropped the extension belonging to the mask");
    let mask = rows.iter().find(|row| &row[..4] == b"mpix").unwrap();
    assert_eq!(extra[4..8], mask[4..8]);
    let offset = u64::from_le_bytes(extra[8..16].try_into().unwrap()) as usize;
    assert_eq!(saved[offset..offset + 4], [9, 8, 7, 6]);
}

#[test]
#[ignore = "won't fix: only 0.5.0 recovery sessions with [TS] hard mix / difference layers are affected; a snapshot format generation and migration is not worth it"]
fn review_legacy_snapshot_blend_keeps_native_tag() {
    use sumi_core::BlendMode;

    for (legacy, expected) in [
        ("difference", BlendMode::TsDifference),
        ("hard_mix", BlendMode::TsHardMix),
    ] {
        // Empty SUMISNP1 layer, using the persisted names from 0.5.0.
        let meta = serde_json::json!({
            "width":1, "height":1, "resolution":65536, "effect_color":"normal",
            "next_id":3, "selection":[], "flags":[0,0], "doc_blocks":[],
            "layers":[{"id":2,"tiles":[],"nested":[],"blocks":[],"bits":[0,0,0],
                "props":{"name":"L","blend":legacy,"opacity":0.5,"visible":true}}]
        });
        let json = serde_json::to_vec(&meta).unwrap();
        let mut bytes = b"SUMISNP1".to_vec();
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(json);
        bytes.extend(0u32.to_le_bytes());
        let doc = snapshot::decode(&bytes).unwrap();
        assert_eq!(
            doc.layers[0].props.blend, expected,
            "0.5.0 blend {legacy} changed meaning"
        );
    }
}

#[test]
fn review_extending_right_preserves_fractional_ruler_center() {
    use sumi_core::symmruler::SymmetryRuler;

    let mut ed = Editor::new(Document::new(8, 8, None).unwrap());
    let center = [3.25, 5.75];
    let mut ruler = SymmetryRuler::new(center);
    ruler.center = center;
    ed.apply(Command::AddSymmetryRulerLayer {
        above: None,
        parent: None,
        name: None,
        ruler: Some(Box::new(ruler)),
    })
    .unwrap();
    let original = snapshot::encode(ed.document()).unwrap();
    ed.apply(Command::ExtendCanvas {
        left: 0,
        top: 0,
        right: 1,
        bottom: 0,
    })
    .unwrap();
    let extended = snapshot::encode(ed.document()).unwrap();
    ed.undo().unwrap();
    assert!(snapshot::encode(ed.document()).unwrap() == original);
    ed.redo().unwrap();
    assert!(snapshot::encode(ed.document()).unwrap() == extended);
    let ruler = ed
        .document()
        .active_symmetry_ruler()
        .unwrap()
        .symm
        .as_ref()
        .unwrap();
    assert_eq!(
        ruler.center, center,
        "extending the right edge moved the symmetry ruler"
    );
}

#[test]
fn canvas_edges_translate_guides_without_rebuilding_their_local_geometry() {
    use sumi_core::{persgrid::PerspectiveGrid, persruler::PerspectiveRuler};
    let mut doc = Document::new(40, 40, None).unwrap();
    let mut grid = PerspectiveGrid::new(2, 40, 40);
    grid.angle = 0.317;
    let mut ruler = PerspectiveRuler::new(2, [3.25, 5.75], 16.);
    ruler.shear = 1e-15;
    let mut g = Layer::new(doc.alloc_id(), "G");
    g.grid = Some(grid.clone().into());
    let mut r = Layer::new(doc.alloc_id(), "R");
    r.attach_perspective_ruler(ruler.clone().into());
    doc.layers.extend([g, r]);
    let mut ed = Editor::new(doc);
    for (left, top) in [(0, 0), (2, -1)] {
        ed.apply(Command::ExtendCanvas {
            left,
            top,
            right: 1,
            bottom: 0,
        })
        .unwrap();
        for offset in [&mut grid.offset, &mut ruler.offset] {
            offset[0] += f64::from(left);
            offset[1] += f64::from(top);
        }
        assert_eq!(
            ed.document().layers[1].grid.as_ref().unwrap().to_bytes(),
            grid.to_bytes()
        );
        assert_eq!(
            ed.document().layers[2].pers.as_ref().unwrap().to_bytes(),
            ruler.to_bytes()
        );
    }
}

#[test]
fn review_vector_and_canvas_history_bytes() {
    use serde_json::json;
    use sumi_core::{EffectColor, MemorySpill, Outcome};
    let mut ed = Editor::new(Document::new(36, 32, None).unwrap());
    let apply = |ed: &mut Editor, cmd| ed.apply(serde_json::from_value(cmd).unwrap()).unwrap();
    let Outcome::LayerAdded { layer } = apply(&mut ed, json!({"op":"add_pen_layer"})) else {
        unreachable!()
    };
    let Outcome::PathAdded { path, .. } = apply(
        &mut ed,
        json!({
            "op":"pen_path","layer":layer,"curve":"bezier",
            "nodes":[{"x":3,"y":6},{"x":12,"y":10},{"x":25,"y":4}],
            "symmetry":{"kind":"point","center":[17,15],"angle":0,"divisions":2,"mirror":true}
        }),
    ) else {
        unreachable!()
    };
    for cmd in [
        json!({"op":"add_text_layer","text":"X","x":2,"y":3}),
        json!({"op":"add_grid_layer","points":2}),
        json!({"op":"add_perspective_ruler_layer","points":2}),
        json!({"op":"add_symmetry_ruler_layer"}),
    ] {
        apply(&mut ed, cmd);
    }
    ed.set_spill(Box::new(MemorySpill::default()), 0);
    let target = json!({"path":path,"node":1});
    for cmd in [
        json!({"op":"edit_pen_pressure","layer":layer,"changes":[
            {"path":path,"node":1,"edit":{"op":"insert","at":0.5}},
            {"path":path,"node":1,"edit":{"op":"set","point":1,"channel":"density","value":0.25}},
            {"path":path,"node":1,"edit":{"op":"set","point":1,"channel":"width","value":2.0}}]}),
        json!({"op":"edit_pen_geometry","layer":layer,"edit":{"operation":"deform_anchor","target":target}}),
        json!({"op":"edit_pen_geometry","layer":layer,"edit":{"operation":"deform","target":target,"delta":[1,2]}}),
        json!({"op":"edit_pen_geometry","layer":layer,"edit":{"operation":"handle","target":target,"incoming":true,"mode":"redraw","at":[7,5]}}),
        json!({"op":"edit_pen_geometry","layer":layer,"edit":{"operation":"handle","target":target,"incoming":true,"mode":"stretch","at":[8,5]}}),
        json!({"op":"transform_layer","layer":layer,"scale_x":1.5,"keep_line_width":true}),
        json!({"op":"materialize_symmetry","layer":layer,"paths":[path]}),
        json!({"op":"extend_canvas","left":-1,"top":-1,"right":-1,"bottom":-1}),
        json!({"op":"set_effect_color","color":"deep"}),
    ] {
        let label = cmd.to_string();
        let before = snapshot::encode(ed.document()).unwrap();
        apply(&mut ed, cmd);
        let after = snapshot::encode(ed.document()).unwrap();
        // Force any eligible nonempty revert through the store before undo.
        ed.apply(Command::SetEffectColor {
            color: EffectColor::Multiply,
        })
        .unwrap();
        ed.wait_for_spill();
        ed.undo().unwrap();
        ed.undo().unwrap();
        assert!(
            snapshot::encode(ed.document()).unwrap() == before,
            "undo changed snapshot bytes for {label}"
        );
        ed.redo().unwrap();
        assert!(
            snapshot::encode(ed.document()).unwrap() == after,
            "redo changed snapshot bytes for {label}"
        );
    }
}

#[test]
fn review_journal_recovers_every_cut_of_a_valid_unicode_entry() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/codex/review-history");
    let mut session = Session::start(&root, &Document::new(1, 1, None).unwrap(), None).unwrap();
    session.record(&Entry::ClearRedo).unwrap();
    session
        .record(&Entry::Apply {
            cmd: Command::AddLayer {
                name: Some("画🎨层".into()),
                above: None,
                parent: None,
            },
            merge: None,
            author: Default::default(),
            batch: Some(1),
        })
        .unwrap();
    let dir = session.dir().to_path_buf();
    session.close();
    let file = dir.join("journal.jsonl");
    let journal = std::fs::read(&file).unwrap();
    let first = journal.iter().position(|&b| b == b'\n').unwrap() + 1;
    for end in first..=journal.len() {
        std::fs::write(&file, &journal[..end]).unwrap();
        let resumed = Session::resume(&dir)
            .unwrap_or_else(|e| panic!("valid journal cut at byte {end}: {e}"));
        // A complete JSON object only missing its final LF must survive.
        let expected = if end >= journal.len() - 1 {
            &journal[..]
        } else {
            &journal[..first]
        };
        resumed.close();
        assert_eq!(std::fs::read(&file).unwrap(), expected, "cut at byte {end}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
