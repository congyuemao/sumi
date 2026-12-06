use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sumi_core::{Color, Command, Document, Layer, LayerMask};
use sumi_format::history::{self, Entry, Session};
use sumi_format::{load, load_bytes, load_psd_bytes, psd_bytes, save, save_bytes};

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/codex/test-env");
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!("review071-{label}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn native_block_offset(bytes: &[u8], tag: &[u8; 4]) -> usize {
    let count = u32::from_le_bytes(bytes[32..36].try_into().unwrap()) as usize;
    let entry = bytes[64..64 + 16 * count]
        .as_chunks::<16>()
        .0
        .iter()
        .find(|entry| &entry[..4] == tag)
        .unwrap();
    u64::from_le_bytes(entry[8..16].try_into().unwrap()) as usize
}

#[test]
fn native_keeps_foreign_pixel_rect_when_resaved() {
    let mut narrow = Document::new(32, 32, None).unwrap();
    narrow.layers[0].set_pixel(1, 1, [1.0; 4]);
    let narrow_bytes = save_bytes(&narrow).unwrap();

    let mut wide = Document::new(64, 32, None).unwrap();
    wide.layers[0].set_pixel(1, 1, [1.0; 4]);
    let mut bytes = save_bytes(&wide).unwrap();
    // External file with a 64x32 integrated image and one 32x32 extension layer.
    // Both image streams come from normal saves. lpix is the last TOC member.
    let record = native_block_offset(&bytes, b"layr");
    bytes[record + 16..record + 20].copy_from_slice(b"extn");
    bytes[record + 36..record + 40].copy_from_slice(&1i32.to_le_bytes());
    bytes.truncate(native_block_offset(&bytes, b"lpix"));
    bytes.extend_from_slice(&narrow_bytes[native_block_offset(&narrow_bytes, b"lpix")..]);
    assert_eq!(
        sumi_format::read_flattened(&bytes).unwrap().2,
        wide.render_rgba8()
    );

    let imported = load_bytes(&bytes).unwrap().doc;
    let original = imported.layers[0].foreign.as_ref().unwrap();
    let saved = save_bytes(&imported).unwrap();
    let reopened = load_bytes(&saved).expect("saved foreign lpix must still fit its layer record");
    assert_eq!(reopened.doc.layers[0].foreign.as_ref(), Some(original));
}

#[test]
fn native_only_publishes_a_readable_imported_layer_count() {
    let dir = TestDir::new("layer-count");
    let target = dir.0.join("drawing.sai2");
    let mut doc = Document::new(1, 1, None).unwrap();
    let original = save_bytes(&doc).unwrap();
    fs::write(&target, &original).unwrap();
    let count = sumi_core::document::MAX_LAYERS + 1;
    doc.layers = (0..count).map(|i| Layer::new(i as u32 + 2, "L")).collect();
    let (psd, _) = psd_bytes(&doc, false).unwrap();
    if let Ok(imported) = load_psd_bytes(&psd) {
        assert_eq!(imported.doc.layers.len(), count);
        if save(&imported.doc, &target).is_ok() {
            let loaded = load(&target).expect("published .sai2 must reopen after PSD import");
            assert_eq!(loaded.doc.layers.len(), count);
        } else {
            assert_eq!(fs::read(&target).unwrap(), original);
        }
    }
}

#[test]
fn psd_keeps_off_canvas_folder_mask_with_its_child() {
    let mut doc = Document::new(8, 8, Some(Color::WHITE)).unwrap();
    let mut paint = doc.layers.pop().unwrap();
    paint.set_pixel(-1, 2, [1.0, 0.0, 0.0, 1.0]);
    let mut folder = Layer::folder(doc.alloc_id(), "group", vec![paint]);
    let mut mask = LayerMask::new();
    mask.hide_mut().set(-1, 2, 1.0);
    folder.mask = Some(mask);
    doc.layers.push(folder);
    let values = [false, true].map(|big| {
        let (bytes, _) = psd_bytes(&doc, big).unwrap();
        let reopened = load_psd_bytes(&bytes).unwrap().doc;
        let folder = &reopened.layers[0];
        assert_eq!(folder.children()[0].pixel(-1, 2), [1.0, 0.0, 0.0, 1.0]);
        folder.mask.as_ref().unwrap().value(-1, 2)
    });
    assert_eq!(values, [1.0, 1.0], "lost off-canvas folder mask in PSD/PSB");
}

#[test]
fn psd_preserves_print_display_units() {
    let mut doc = Document::new(2, 1, Some(Color::WHITE)).unwrap();
    doc.resolution = 100 * 65536;
    doc.file_extra.flags = [1, 1]; // inches and pixels per centimetre
    let units = [false, true].map(|big| {
        let (bytes, _) = psd_bytes(&doc, big).unwrap();
        let reopened = load_psd_bytes(&bytes).unwrap().doc;
        assert_eq!(reopened.resolution, doc.resolution);
        reopened.file_extra.flags
    });
    assert_eq!(
        units, [doc.file_extra.flags; 2],
        "lost print display units in PSD/PSB"
    );
}

#[test]
fn native_can_replace_a_legal_long_filename() {
    let dir = TestDir::new("filename");
    let target = dir.0.join(format!("{}.sai2", "a".repeat(250)));
    let mut doc = Document::new(1, 1, None).unwrap();
    let original = save_bytes(&doc).unwrap();
    fs::write(&target, &original).expect("fixture target must be a legal name");
    doc.layers[0].set_pixel(0, 0, [1.0; 4]);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Short-name control: refuse replacement only after encoding the temporary file.
        let short = dir.0.join("short.sai2");
        fs::write(&short, &original).unwrap();
        let guard = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&short)
            .unwrap();
        let failed = save(&doc, &short).unwrap_err();
        assert!(matches!(failed, sumi_format::Error::Io(_)), "{failed}");
        drop(guard);
        assert_eq!(fs::read(&short).unwrap(), original);
        assert_eq!(
            fs::read_dir(&dir.0).unwrap().count(),
            2,
            "left a temporary file"
        );
    }
    save(&doc, &target).expect("saving to an existing legal filename must succeed");
    assert_eq!(load(&target).unwrap().doc.layers[0].pixel(0, 0), [1.0; 4]);
}

#[test]
fn exports_can_replace_legal_long_filenames() {
    let dir = TestDir::new("export-filenames");
    let doc = Document::new(1, 1, Some(Color::WHITE)).unwrap();
    for ext in ["png", "psd", "psb"] {
        let path = dir.0.join(format!("{}.{ext}", "a".repeat(251)));
        fs::write(&path, b"old").unwrap();
        if ext == "png" {
            sumi_core::io::write_png(&doc, &path).unwrap();
            assert!(fs::read(path).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
        } else {
            sumi_format::save_psd(&doc, &path, ext == "psb").unwrap();
            assert_eq!(sumi_format::load_psd(&path).unwrap().doc.width, 1);
        }
    }
}

#[test]
fn native_rejects_over_budget_layer_before_replacing_old_file() {
    let dir = TestDir::new("pixel-budget");
    let path = dir.0.join("drawing.sai2");
    let original = save_bytes(&Document::new(1, 1, None).unwrap()).unwrap();
    fs::write(&path, &original).unwrap();
    let mut doc = Document::new(16384, 16385, None).unwrap();
    let layer = &mut doc.layers[0];
    layer.set_pixel(0, 0, [1.0; 4]);
    let tile = layer.tiles[&(0, 0)].clone();
    for y in 0..64 {
        for x in 0..64 {
            layer.tiles.insert((x, y), tile.clone());
        }
    }
    layer.tiles.insert((0, 64), tile);
    let error = save(&doc, &path).unwrap_err().to_string();
    assert!(error.contains("too large for sumi to reopen"), "{error}");
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn native_checks_total_record_and_directory_limits_before_replacement() {
    let dir = TestDir::new("metadata-budget");
    let path = dir.0.join("drawing.sai2");
    let mut doc = Document::new(1, 1, None).unwrap();
    let original = save_bytes(&doc).unwrap();
    fs::write(&path, &original).unwrap();
    let block = sumi_core::RawBlock {
        tag: *b"extn",
        data: vec![0; (1 << 20) - 256].into(),
    };
    doc.layers = (2..259)
        .map(|id| {
            let mut layer = Layer::new(id, "L");
            layer.file_extra.nested.push(block.clone());
            layer
        })
        .collect();
    assert!(
        save(&doc, &path)
            .unwrap_err()
            .to_string()
            .contains("256 MiB")
    );
    assert_eq!(fs::read(&path).unwrap(), original);

    doc.layers.truncate(1);
    doc.file_extra.blocks = vec![(block, 1); 100_000];
    assert!(
        save(&doc, &path)
            .unwrap_err()
            .to_string()
            .contains("directory entries")
    );
    assert_eq!(fs::read(&path).unwrap(), original);
}

// Retention compares whole milliseconds and uses max(creation time, journal mtime).
fn past_updated_time(root: &Path) {
    let updated = history::list(root)[0].updated;
    while SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        <= u128::from(updated)
    {
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn cleanup_retains_a_saved_session_when_journal_cannot_be_read() {
    let root = TestDir::new("journal");
    let doc = Document::new(1, 1, None).unwrap();
    let file = root.0.join("drawing.sai2");
    save(&doc, &file).unwrap();
    let mut session = Session::start(&root.0, &doc, None).unwrap();
    session.saved(&file).unwrap();
    let dir = session.dir().to_owned();
    session.close();
    // A complete entry from a newer version cannot be classified by this reader.
    let mut journal = fs::OpenOptions::new()
        .append(true)
        .open(dir.join("journal.jsonl"))
        .unwrap();
    journal.write_all(b"{\"e\":\"future_edit\"}\n").unwrap();
    drop(journal);
    past_updated_time(&root.0);
    let removed = history::prune(&root.0, Duration::from_secs(86400), Duration::ZERO);
    assert_eq!(
        removed, 0,
        "unreadable history was classified as unlinked and deleted"
    );
    assert!(dir.join("base.snap").is_file());
}

#[test]
fn cleanup_expires_only_the_unsaved_tail_after_an_mcp_crash() {
    let root = TestDir::new("mcp-retention");
    let mcp = history::mcp_root(&root.0);
    let file = root.0.join("drawing.sai2");
    let doc = Document::new(1, 1, None).unwrap();
    save(&doc, &file).unwrap();
    let mut session = Session::start(&mcp, &doc, None).unwrap();
    session.saved(&file).unwrap();
    session
        .record(&Entry::Apply {
            cmd: Command::AddLayer {
                name: None,
                above: None,
                parent: None,
            },
            merge: None,
            author: Default::default(),
            batch: None,
        })
        .unwrap();
    session.wait();
    drop(session); // same on-disk state as a process exit without close()
    past_updated_time(&mcp);
    history::prune_all(&root.0, Duration::from_secs(86400), Duration::ZERO);
    let sessions = history::list(&mcp);
    assert_eq!(sessions.len(), 1, "linked prefix must survive");
    assert_eq!(
        sessions[0].entries, 1,
        "expired MCP edits still follow the linked save"
    );
}

#[test]
fn native_renaming_a_layer_cannot_publish_an_unreadable_record() {
    let dir = TestDir::new("rename-layer");
    let path = dir.0.join("drawing.sai2");
    let mut doc = Document::new(1, 1, None).unwrap();
    doc.layers[0].props.name = "A".into();
    doc.layers[0].file_extra.nested.push(sumi_core::RawBlock {
        tag: *b"extn",
        data: vec![42; (1 << 20) - 100].into(),
    });
    save(&doc, &path).unwrap();
    let original = fs::read(&path).unwrap();
    let mut opened = load(&path)
        .expect("original with its extension record must open")
        .doc;
    opened.layers[0].props.name = "A".repeat(64);
    if save(&opened, &path).is_ok() {
        let back = load(&path)
            .expect("renaming a valid layer must not publish an unreadable file")
            .doc;
        assert_eq!(back.layers[0].props.name, opened.layers[0].props.name);
        assert_eq!(
            back.layers[0].file_extra.nested,
            opened.layers[0].file_extra.nested
        );
    } else {
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}
