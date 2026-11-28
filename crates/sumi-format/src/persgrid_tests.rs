use std::sync::Arc;
use sumi_core::{Document, Foreign, Layer, RawBlock, VectorKind, persgrid::PerspectiveGrid};

#[test]
fn grid_file_headers_blocks_snapshot_and_exports() {
    let mut doc = Document::new(80, 60, None).unwrap();
    doc.layers[0].set_pixel(10, 10, [1.0, 0.0, 0.0, 1.0]);
    let pixels = doc.render_rgba8();
    let mut grid = PerspectiveGrid::new(3, 80, 60);
    grid.angle = 0.25;
    grid.offset = [2.0, -3.0];
    grid.divisions = [7, 8, 9];
    grid.snap = [2, 1];
    grid.extra = b"more\x04\0\0\0\x01\x02\x03\x04".to_vec();
    let block = grid.to_bytes();
    let mut layer = Layer::new(doc.alloc_id(), "grid test");
    layer.grid = Some(Arc::new(grid.clone()));
    doc.layers.push(layer);
    let bytes = crate::save_bytes(&doc).unwrap();
    let loaded = crate::load_bytes(&bytes).unwrap();
    assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    let l = &loaded.doc.layers[1];
    assert!(l.tiles.is_empty() && l.foreign.is_none());
    assert_eq!(l.grid.as_deref(), Some(&grid));
    assert_eq!(loaded.doc.layer_infos()[1].grid, doc.layer_infos()[1].grid);
    assert_eq!(loaded.doc.render_rgba8(), pixels);
    assert_eq!(crate::read_flattened(&bytes).unwrap().2, pixels);
    let info = crate::container::parse(&bytes).unwrap();
    let li = info.layers.iter().find(|l| l.name == "grid test").unwrap();
    assert_eq!(li.kind, "grid");
    let record = info
        .entries
        .iter()
        .find(|e| e.id == li.id && e.tag == *b"layr")
        .unwrap()
        .data(&bytes);
    // Keep the old foreign-layer header rectangle, measured in 32px blocks.
    let expected: Vec<u8> = [0i32, 0, 3, 2]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    assert_eq!(&record[28..44], expected);
    let stored = info
        .entries
        .iter()
        .find(|e| e.id == li.id && e.tag == *b"grid")
        .unwrap()
        .data(&bytes);
    assert_eq!(stored, block);
    assert!(
        !info
            .entries
            .iter()
            .any(|e| e.id == li.id && e.tag == *b"lpix")
    );
    let again = crate::save_bytes(&loaded.doc).unwrap();
    let again_info = crate::container::parse(&again).unwrap();
    assert_eq!(
        again_info
            .entries
            .iter()
            .find(|e| e.tag == *b"grid")
            .unwrap()
            .data(&again),
        stored
    );
    let back = crate::snapshot::decode(&crate::snapshot::encode(&doc).unwrap()).unwrap();
    assert_eq!(back.layers[1].grid, doc.layers[1].grid);
    assert_eq!(back.render_rgba8(), pixels);
    let (psd, _) = crate::psd_bytes(&doc, false).unwrap();
    let psd = crate::psd::decode(&psd).unwrap();
    assert_eq!(psd.layers.len(), 1);
    assert_eq!(psd.composite, pixels);
}

#[test]
fn invalid_grid_and_pers_stay_verbatim_and_degenerate_grid_stays_editable() {
    for (tag, kind, data, parsed) in [
        (
            *b"grid",
            VectorKind::PerspectiveGrid,
            b"bad!".to_vec(),
            false,
        ),
        (
            *b"pers",
            VectorKind::PerspectiveRuler,
            b"pers1234".to_vec(),
            false,
        ),
        (
            *b"grid",
            VectorKind::PerspectiveGrid,
            {
                let mut g = PerspectiveGrid::new(2, 40, 30);
                g.corners = [[1.0; 2]; 4];
                g.to_bytes()
            },
            true,
        ),
    ] {
        let mut doc = Document::new(40, 30, None).unwrap();
        doc.layers[0].foreign = Some(Foreign {
            kind,
            tag,
            blocks: vec![RawBlock {
                tag,
                data: Arc::from(data.clone()),
            }],
        });
        let loaded = crate::load_bytes(&crate::save_bytes(&doc).unwrap()).unwrap();
        let l = &loaded.doc.layers[0];
        if parsed {
            assert!(l.foreign.is_none());
            assert_eq!(l.grid.as_ref().unwrap().to_bytes(), data);
            assert!(l.grid.as_ref().unwrap().map([0.5; 2]).is_none());
        } else {
            assert!(l.grid.is_none());
            assert_eq!(l.foreign, doc.layers[0].foreign);
        }
    }
}

#[test]
fn old_snapshot_without_grid_field_remains_readable() {
    let doc = Document::new(8, 8, None).unwrap();
    let bytes = crate::snapshot::encode(&doc).unwrap();
    let len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let mut meta: serde_json::Value = serde_json::from_slice(&bytes[12..12 + len]).unwrap();
    for l in meta["layers"].as_array_mut().unwrap() {
        l.as_object_mut().unwrap().remove("grid");
    }
    let meta = serde_json::to_vec(&meta).unwrap();
    let mut old = bytes[..8].to_vec();
    old.extend((meta.len() as u32).to_le_bytes());
    old.extend(meta);
    old.extend(&bytes[12 + len..]);
    let back = crate::snapshot::decode(&old).unwrap();
    assert_eq!(back.layer_infos(), doc.layer_infos());
}
