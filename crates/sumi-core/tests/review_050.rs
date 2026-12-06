use std::collections::HashSet;
use std::io;
use sumi_core::document::MAX_LAYER_ID;
use sumi_core::{Color, Command, Document, Editor, Layer, MemorySpill, SpillStore, Target};

#[test]
fn review_duplicate_folder_allocates_distinct_ids_across_wrap() {
    let mut doc = Document::new(8, 8, None).unwrap();
    let folder = MAX_LAYER_ID - 1;
    let first = doc.alloc_id();
    let second = doc.alloc_id();
    doc.layers.push(Layer::folder(
        folder,
        "source",
        vec![Layer::new(first, "first"), Layer::new(second, "second")],
    ));
    let mut editor = Editor::new(doc);
    editor
        .apply(Command::DuplicateLayer { layer: folder })
        .unwrap();
    let ids: Vec<_> = editor.document().walk().iter().map(|l| l.id).collect();
    assert!(
        ids.contains(&MAX_LAYER_ID),
        "the duplicate must cross the wrap"
    );
    let unique: HashSet<_> = ids.iter().collect();
    assert_eq!(
        unique.len(),
        ids.len(),
        "layer IDs after duplication: {ids:?}"
    );
}

#[test]
fn review_trim_rejects_disjoint_selected_pixels_outside_canvas() {
    use sumi_core::selection::Combine;
    let mut ed = Editor::new(Document::new(8, 8, None).unwrap());
    let layer = ed.document().layers[0].id;
    ed.apply(Command::Fill {
        layer,
        color: Color::BLACK,
        opacity: 1.0,
        target: Target::Pixels,
    })
    .unwrap();
    for (x, y) in [(0.0, 7.0), (7.0, 0.0)] {
        ed.apply(Command::SelectRect {
            x0: x,
            y0: y,
            x1: x + 1.0,
            y1: y + 1.0,
            combine: Combine::Add,
        })
        .unwrap();
    }
    ed.apply(Command::MovePixels {
        layer,
        dx: 2,
        dy: 2,
    })
    .unwrap();
    for y in 0..8 {
        for x in 0..8 {
            assert_eq!(ed.document().selection().get(x, y), 0.0);
        }
    }
    assert!(
        ed.apply(Command::TrimCanvas).is_err(),
        "trim accepted an empty intersection; canvas is {}x{}",
        ed.document().width,
        ed.document().height
    );
}

#[test]
fn review_undo_moves_encoded_mask_while_store_is_blocked() {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::Duration;

    struct GatedStore {
        memory: MemorySpill,
        encoded: Sender<()>,
        resume: Receiver<()>,
    }
    impl SpillStore for GatedStore {
        fn put(&mut self, bytes: Vec<u8>) -> io::Result<u64> {
            self.encoded.send(()).unwrap();
            self.resume
                .recv_timeout(Duration::from_secs(15))
                .map_err(io::Error::other)?;
            self.memory.put(bytes)
        }
        fn get(&mut self, id: u64) -> io::Result<Vec<u8>> {
            self.memory.get(id)
        }
    }

    let mut doc = Document::new(8, 8, None).unwrap();
    let mut mask = sumi_core::LayerMask::default();
    mask.hide_mut().set(3, 3, 1.0);
    let tile_address = mask.hide.tiles[&(0, 0)].as_ptr();
    doc.layers[0].mask = Some(mask);
    let mut ed = Editor::new(doc);
    let (encoded, writing) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    ed.set_spill(
        Box::new(GatedStore {
            memory: Default::default(),
            encoded,
            resume,
        }),
        0,
    );
    let layer = ed.document().layers[0].id;
    ed.apply(Command::DeleteMask { layer }).unwrap();
    ed.apply(Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    })
    .unwrap();
    writing.recv_timeout(Duration::from_secs(15)).unwrap();
    ed.undo().unwrap();
    ed.undo().unwrap();
    let restored = &ed.document().layers[0].mask.as_ref().unwrap().hide;
    let moved = restored.tiles[&(0, 0)].as_ptr() == tile_address;
    assert_eq!(restored.get(3, 3), 1.0);
    release.send(()).unwrap();
    ed.wait_for_spill();
    assert!(
        moved,
        "undo copied the mask tile after encoding was complete"
    );
}

struct FullStore;

impl SpillStore for FullStore {
    fn put(&mut self, _: Vec<u8>) -> io::Result<u64> {
        Err(io::Error::other("disk full"))
    }
    fn get(&mut self, _: u64) -> io::Result<Vec<u8>> {
        unreachable!("no write succeeded")
    }
}

#[test]
fn review_replacing_failed_spill_store_releases_resident_memory() {
    let mut editor = Editor::new(Document::new(8, 8, None).unwrap());
    let layer = editor.document().layers[0].id;
    editor.set_spill(Box::new(FullStore), 0);
    for color in [Color::WHITE, Color::BLACK] {
        editor
            .apply(Command::Fill {
                layer,
                color,
                opacity: 1.0,
                target: Target::Pixels,
            })
            .unwrap();
    }
    let add = || Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    };
    editor.apply(add()).unwrap(); // the newest record has no pixel payload
    editor.wait_for_spill();
    assert_eq!(editor.take_spill_warning().as_deref(), Some("disk full"));
    editor.set_spill(Box::new(MemorySpill::default()), 0);
    editor.apply(add()).unwrap();
    editor.wait_for_spill();
    assert!(editor.spill_error().is_none());
    assert_eq!(
        editor.history_memory(),
        0,
        "resident bytes after replacing the store"
    );
}
