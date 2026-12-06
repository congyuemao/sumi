use std::sync::Arc;

use sumi_core::persgrid::PerspectiveGrid;
use sumi_core::{Command, Document, Editor, Layer, LayerMask, MemorySpill};

#[test]
fn review_grid_translation_respects_position_lock() {
    let mut doc = Document::new(64, 64, None).unwrap();
    let original = PerspectiveGrid::new(2, 64, 64);
    doc.layers[0].grid = Some(Arc::new(original.clone()));
    doc.layers[0].props.locks.position = true;
    let layer = doc.layers[0].id;
    let mut editor = Editor::new(doc);
    let result = editor.apply(Command::SetGrid {
        layer,
        grid: original.translated(12.0, 8.0).unwrap(),
    });
    assert!(
        result.is_err(),
        "position-locked grid accepted a translation: {result:?}"
    );
}

#[test]
fn review_grid_translation_respects_parent_position_lock() {
    let mut doc = Document::new(64, 64, None).unwrap();
    let original = PerspectiveGrid::new(2, 64, 64);
    let grid_id = doc.alloc_id();
    let mut grid = Layer::new(grid_id, "grid");
    grid.grid = Some(Arc::new(original.clone()));
    let folder_id = doc.alloc_id();
    let mut folder = Layer::folder(folder_id, "locked folder", vec![grid]);
    folder.props.locks.position = true;
    doc.layers.push(folder);
    let mut editor = Editor::new(doc);
    let result = editor.apply(Command::SetGrid {
        layer: grid_id,
        grid: original.translated(12.0, 8.0).unwrap(),
    });
    assert!(
        result.is_err(),
        "parent position lock did not reject translation: {result:?}"
    );
}

#[test]
fn review_grid_malformed_subblocks_are_rejected_without_panicking() {
    let bytes = PerspectiveGrid::new(3, 64, 64).to_bytes();
    for end in 0..bytes.len() {
        assert!(
            PerspectiveGrid::parse(&bytes[..end]).is_none(),
            "truncation at {end}"
        );
    }
    for tag in [*b"angl", *b"vpen", *b"snap", *b"????"] {
        for len in [0x7fff_ffff_u32, 0xffff_fff8, u32::MAX] {
            let mut malformed = bytes[..0x9c].to_vec();
            malformed.extend(tag);
            malformed.extend(len.to_le_bytes());
            malformed.extend([0; 4]);
            assert!(PerspectiveGrid::parse(&malformed).is_none());
        }
    }
    for offset in (0x18..0x98).step_by(8).chain([0xa4]) {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut malformed = bytes.clone();
            malformed[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
            assert!(PerspectiveGrid::parse(&malformed).is_none());
        }
    }
}

#[test]
fn review_spilled_folder_preserves_grid_masks_and_grid_edit_history() {
    let mut doc = Document::new(64, 64, None).unwrap();
    let mut original = PerspectiveGrid::new(3, 64, 64);
    original.extra = b"more\x04\0\0\0abcd".to_vec();
    let grid_id = doc.alloc_id();
    let mut grid = Layer::new(grid_id, "masked grid");
    grid.grid = Some(Arc::new(original.clone()));
    let mut mask = LayerMask::new();
    mask.enabled = false;
    mask.flags = [4, 3, 2, 1];
    mask.hide_mut().tile_mut((0, 0))[0] = 0.5;
    grid.mask = Some(mask.clone());
    let folder_id = doc.alloc_id();
    let mut folder = Layer::folder(folder_id, "folder", vec![grid]);
    folder.mask = Some(mask.clone());
    doc.layers.push(folder);
    let mut editor = Editor::new(doc);
    editor.set_spill(Box::new(MemorySpill::default()), 0);
    let moved = original.translated(3.0, 4.0).unwrap();
    editor
        .apply(Command::SetGrid {
            layer: grid_id,
            grid: moved.clone(),
        })
        .unwrap();
    editor
        .apply(Command::DeleteLayer { layer: folder_id })
        .unwrap();
    editor
        .apply(Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap();
    editor.undo().unwrap();
    editor.undo().unwrap();
    assert_eq!(
        editor.document().layer(grid_id).unwrap().grid.as_deref(),
        Some(&moved)
    );
    for id in [grid_id, folder_id] {
        let restored = editor.document().layer(id).unwrap().mask.as_ref().unwrap();
        assert!(!restored.enabled);
        assert_eq!(restored.flags, mask.flags);
        assert_eq!(restored.value(0, 0), 0.5);
    }
    editor.undo().unwrap();
    assert_eq!(
        editor.document().layer(grid_id).unwrap().grid.as_deref(),
        Some(&original)
    );
    editor.redo().unwrap();
    editor.redo().unwrap();
    assert!(editor.document().layer(folder_id).is_err());
    editor.undo().unwrap();
    assert_eq!(
        editor.document().layer(grid_id).unwrap().grid.as_deref(),
        Some(&moved)
    );
}

#[test]
fn review_text_move_respects_position_lock_but_edits_do_not() {
    let mut editor = Editor::new(Document::new(64, 64, None).unwrap());
    let add: Command = serde_json::from_value(serde_json::json!({
        "op": "add_text_layer", "x": 4, "y": 4, "text": "a", "size": 12
    }))
    .unwrap();
    let sumi_core::Outcome::LayerAdded { layer } = editor.apply(add).unwrap() else {
        panic!()
    };
    let set = |v: serde_json::Value| -> Command { serde_json::from_value(v).unwrap() };
    editor
        .apply(set(serde_json::json!({
            "op": "set_layer", "layer": layer, "locks": {"position": true}
        })))
        .unwrap();
    // Same place and new content: allowed.
    editor
        .apply(set(serde_json::json!({
            "op": "set_text", "layer": layer, "text": "ab", "x": 4, "y": 4
        })))
        .unwrap();
    let moved = editor.apply(set(serde_json::json!({
        "op": "set_text", "layer": layer, "x": 9
    })));
    assert!(moved.is_err(), "position-locked text moved: {moved:?}");
}
