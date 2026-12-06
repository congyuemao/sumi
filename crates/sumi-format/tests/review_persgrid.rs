use std::sync::Arc;

use sumi_core::persgrid::PerspectiveGrid;
use sumi_core::{Document, Layer};

#[test]
fn review_grid_snapshot_preserves_nested_masked_layers() {
    let mut doc = Document::new(64, 64, None).unwrap();
    let mut grid = PerspectiveGrid::new(3, 64, 64);
    grid.extra = b"more\x04\0\0\0abcd".to_vec();
    let mut layer = Layer::new(doc.alloc_id(), "grid");
    layer.grid = Some(Arc::new(grid.clone()));
    let mut mask = sumi_core::LayerMask::new();
    mask.enabled = false;
    mask.hide_mut().tile_mut((0, 0))[0] = 0.5;
    layer.mask = Some(mask);
    let grid_id = layer.id;
    let folder_id = doc.alloc_id();
    doc.layers
        .push(Layer::folder(folder_id, "folder", vec![layer]));
    let back =
        sumi_format::snapshot::decode(&sumi_format::snapshot::encode(&doc).unwrap()).unwrap();
    assert_eq!(back.layer(grid_id).unwrap().grid.as_deref(), Some(&grid));
    let mask = back.layer(grid_id).unwrap().mask.as_ref().unwrap();
    assert!(!mask.enabled);
    assert_eq!(mask.value(0, 0), 0.5);
}
