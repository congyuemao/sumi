use std::sync::Arc;
use sumi_core::{Document, Layer, persruler::PerspectiveRuler};

#[test]
fn native_ruler_payload_active_ids_and_snapshot_roundtrip() {
    let mut doc = Document::new(24, 18, None).unwrap();
    let mut r = PerspectiveRuler::new(3, [12.5, 9.5], 24.);
    r.angle = 0.7;
    r.fixed = [false, true, false];
    r.detect = [1, 135];
    r.extra = b"more\x04\0\0\0test".to_vec();
    for (id, visible) in [(77, true), (41, false)] {
        let mut l = Layer::new(id, format!("ruler {id}"));
        l.attach_perspective_ruler(Arc::new(r.clone()));
        l.props.visible = visible;
        doc.layers.push(l);
    }
    let pixels = doc.render_rgba8();
    let file = crate::save_bytes(&doc).unwrap();
    let info = crate::container::parse(&file).unwrap();
    let id = info
        .layers
        .iter()
        .find(|l| l.name == "ruler 77")
        .unwrap()
        .id;
    assert_eq!(info.active_pers, id);
    assert_eq!(info.active_grid, 0);
    assert_eq!(file[0x28..0x2c], id.to_le_bytes());
    assert_eq!(
        info.entries
            .iter()
            .find(|e| e.id == id && e.tag == *b"pers")
            .unwrap()
            .data(&file),
        r.to_bytes()
    );
    assert!(!info.entries.iter().any(|e| e.id == id && e.tag == *b"lpix"));
    let load = crate::load_bytes(&file).unwrap();
    assert!(load.warnings.is_empty(), "{:?}", load.warnings);
    assert_eq!(load.doc.layers[1].pers.as_deref(), Some(&r));
    assert!(load.doc.layers[1].props.visible && !load.doc.layers[2].props.visible);
    assert_eq!(load.doc.render_rgba8(), pixels);
    let again = crate::save_bytes(&load.doc).unwrap();
    let header = crate::container::parse(&again).unwrap();
    assert_eq!(
        header
            .entries
            .iter()
            .find(|e| e.id == header.active_pers && e.tag == *b"pers")
            .unwrap()
            .data(&again),
        r.to_bytes()
    );
    let snapshot = crate::snapshot::decode(&crate::snapshot::encode(&doc).unwrap()).unwrap();
    assert_eq!(snapshot.layers[1].pers, doc.layers[1].pers);
    assert!(!snapshot.layers[2].props.visible);
    let (psd, _) = crate::psd_bytes(&doc, false).unwrap();
    let psd = crate::psd::decode(&psd).unwrap();
    assert_eq!(psd.layers.len(), 1);
    assert_eq!(psd.composite, pixels);
}

#[test]
fn invalid_pers_keeps_payload_and_active_reference() {
    let mut doc = Document::new(24, 18, None).unwrap();
    let data = PerspectiveRuler::new(4, [0.; 2], 200.).to_bytes();
    let mut l = Layer::new(27, "bad");
    l.foreign = Some(sumi_core::Foreign {
        kind: sumi_core::VectorKind::PerspectiveRuler,
        tag: *b"pers",
        blocks: vec![sumi_core::RawBlock {
            tag: *b"pers",
            data: Arc::from(data.clone()),
        }],
    });
    doc.layers.push(l);
    let load = crate::load_bytes(&crate::save_bytes(&doc).unwrap()).unwrap();
    assert!(load.doc.layers[1].pers.is_none());
    assert!(load.doc.layers[1].props.visible);
    let again = crate::save_bytes(&load.doc).unwrap();
    let header = crate::container::parse(&again).unwrap();
    assert_eq!(
        header
            .entries
            .iter()
            .find(|e| e.id == header.active_pers && e.tag == *b"pers")
            .unwrap()
            .data(&again),
        data
    );
}
