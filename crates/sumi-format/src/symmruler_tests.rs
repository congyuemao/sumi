use std::sync::Arc;
use sumi_core::{Document, Layer, symmruler::SymmetryRuler};

#[test]
fn native_symmetry_and_active_row_survive_reopen_and_snapshot() {
    let mut doc = Document::new(24, 18, None).unwrap();
    let mut ruler = SymmetryRuler::new([12., 9.]);
    ruler.angle = 0.25;
    ruler.divisions = 4;
    ruler.mirror = false;
    ruler.extra = b"more\x04\0\0\0test\0\0\0\0".to_vec();
    for active in [false, true] {
        let mut row = Layer::new(doc.alloc_id(), "对称尺");
        row.attach_symmetry_ruler(Arc::new(ruler.clone()));
        row.props.visible = active;
        doc.layers.push(row);
    }
    let id = doc.layers.last().unwrap().id;
    let file = crate::save_bytes(&doc).unwrap();
    assert_eq!(&file[0x34..0x38], &id.to_le_bytes());
    let header = crate::container::parse(&file).unwrap();
    let block = header
        .entries
        .iter()
        .find(|e| e.tag == *b"symm" && e.id == id)
        .unwrap();
    assert_eq!(block.data(&file), ruler.to_bytes());
    assert!(
        !header
            .entries
            .iter()
            .any(|e| e.tag == *b"lpix" && e.id == id)
    );
    let load = crate::load_bytes(&file).unwrap();
    assert!(load.warnings.is_empty(), "{:?}", load.warnings);
    let restored = crate::snapshot::decode(&crate::snapshot::encode(&load.doc).unwrap()).unwrap();
    let active = restored.active_symmetry_ruler().unwrap();
    assert_eq!(active.id, id);
    assert_eq!(active.symm.as_deref(), Some(&ruler));
    assert!(!restored.layers[1].props.visible);
    let mut disabled = file;
    disabled[0x34..0x38].fill(0);
    let load = crate::load_bytes(&disabled).unwrap();
    assert!(load.doc.active_symmetry_ruler().is_none());
    assert!(load.doc.layers[2].symm.is_some());
    assert_eq!(&crate::save_bytes(&load.doc).unwrap()[0x34..0x38], &[0; 4]);
}

#[test]
fn malformed_native_content_preserves_bytes_and_header_reference() {
    // Valid SAI container framing around an incomplete symmetry extension.
    let mut bytes = SymmetryRuler::new([5., 3.]).to_bytes();
    bytes.truncate(36);
    bytes.extend(b"bad!\x10\0\0\0");
    let mut doc = Document::new(8, 8, None).unwrap();
    let id = doc.alloc_id();
    let mut row = Layer::new(id, "损坏的对称尺");
    row.foreign = Some(sumi_core::Foreign {
        kind: sumi_core::VectorKind::SymmetryRuler,
        tag: *b"symm",
        blocks: vec![sumi_core::RawBlock {
            tag: *b"symm",
            data: Arc::from(bytes.clone()),
        }],
    });
    doc.layers.push(row);
    let load = crate::load_bytes(&crate::save_bytes(&doc).unwrap()).unwrap();
    assert!(!load.warnings.is_empty());
    let active = load.doc.active_symmetry_ruler().unwrap();
    assert!(active.symm.is_none());
    assert_eq!(active.id, id);
    let again = crate::save_bytes(&load.doc).unwrap();
    let header = crate::container::parse(&again).unwrap();
    assert_eq!(header.active_symmetry, id);
    assert_eq!(
        header
            .entries
            .iter()
            .find(|e| e.tag == *b"symm" && e.id == id)
            .unwrap()
            .data(&again),
        bytes
    );
}
