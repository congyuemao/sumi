use std::sync::Arc;
use sumi_core::text::{self, TextLayer, TextRun};
use sumi_core::{Color, Document, Layer, VectorKind};

#[test]
fn text_round_trip_block_pixels_and_snapshot() {
    let mut doc = Document::new(200, 120, None).unwrap();
    let mut t = TextLayer::new(
        [25., 30.],
        TextRun {
            text: "Text".into(),
            font: "Microsoft YaHei".into(),
            size: 24.,
            color: Color([30, 60, 200]),
            bold: true,
            italic: false,
        },
    );
    let mut second = t.runs[0].clone();
    second.text = " runs".into();
    second.italic = true;
    t.runs.push(second);
    let block = text::to_bytes(&t);
    let mut layer = Layer::new(doc.alloc_id(), "text test");
    layer.tiles = text::render(&t, (doc.width, doc.height));
    layer.text = Some(Arc::new(t));
    doc.layers.push(layer);
    let pixels = doc.render_rgba8();
    assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
    let bytes = crate::save_bytes(&doc).unwrap();
    let loaded = crate::load_bytes(&bytes).unwrap();
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    let back = loaded.doc;
    let l = &back.layers[1];
    assert!(l.foreign.is_none());
    assert_eq!(text::to_bytes(l.text.as_ref().unwrap()), block);
    assert_eq!(back.render_rgba8(), pixels);
    assert_eq!(back.layer_infos()[1].vector, Some(VectorKind::Text));
    let info = crate::container::parse(&bytes).unwrap();
    let li = info.layers.iter().find(|l| l.name == "text test").unwrap();
    assert_eq!(li.kind, "text");
    let record = info
        .entries
        .iter()
        .find(|e| e.id == li.id && e.tag == *b"layr")
        .unwrap()
        .data(&bytes);
    assert_eq!(&record[28..44], &[0; 16]);
    let entry = info
        .entries
        .iter()
        .find(|e| e.id == li.id && e.tag == *b"text")
        .unwrap();
    let stored = entry.data(&bytes);
    assert_eq!(&stored[..block.len()], block);
    assert!(stored[block.len()..].iter().all(|&b| b == 0));
    let saved_again = crate::save_bytes(&back).unwrap();
    let again = crate::container::parse(&saved_again).unwrap();
    let entry = again.entries.iter().find(|e| e.tag == *b"text").unwrap();
    assert_eq!(entry.data(&saved_again), stored);
    assert!(
        !info
            .entries
            .iter()
            .any(|e| e.id == li.id && e.tag == *b"lpix")
    );
    let snap = crate::snapshot::decode(&crate::snapshot::encode(&doc).unwrap()).unwrap();
    assert_eq!(text::to_bytes(snap.layers[1].text.as_ref().unwrap()), block);
    assert_eq!(snap.render_rgba8(), pixels);
}

#[test]
fn unreadable_text_stays_foreign() {
    let mut doc = Document::new(32, 32, None).unwrap();
    doc.layers[0].foreign = Some(sumi_core::Foreign {
        kind: VectorKind::Text,
        tag: *b"text",
        blocks: vec![sumi_core::RawBlock {
            tag: *b"text",
            data: Arc::from(&b"invalid!"[..]),
        }],
    });
    let loaded = crate::load_bytes(&crate::save_bytes(&doc).unwrap()).unwrap();
    assert!(loaded.doc.layers[0].text.is_none());
    assert_eq!(loaded.doc.layers[0].foreign, doc.layers[0].foreign);
}
