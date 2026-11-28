use sumi_core::tile::Tile;
use sumi_core::{BlendMode, Document, Layer};
use sumi_gpu::{Compositor, Error, PowerPreference};

fn device() -> Option<Compositor> {
    match Compositor::new(PowerPreference::LowPower) {
        Ok(gpu) => Some(gpu),
        Err(Error::NoAdapter(reason)) => {
            eprintln!("SKIP GPU: {reason}");
            None
        }
        Err(err) => panic!("GPU initialization failed: {err}"),
    }
}

#[test]
fn cached_load_preserves_maskless_hard_mix_threshold() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = device() else {
        return;
    };
    let mut doc = Document::new(1, 1, None).unwrap();
    let gray = |v| Tile::filled([v, v, v, 1.0]);
    let mut bottom = Layer::new(1, "50% gray");
    bottom.tiles.insert((0, 0), gray(0.5));
    let mut tint = Layer::new(2, "slightly darker");
    tint.props.opacity = 0.01;
    tint.tiles.insert((0, 0), gray(0.5 - 1.0 / 32768.0));
    let mut top = Layer::new(3, "threshold");
    top.tiles.insert((0, 0), gray(0.5));
    top.props.blend = BlendMode::HardMix;
    doc.layers = vec![bottom, tint, top];
    let key = [(0, 0)];
    let cpu = doc.render_tiles_premul8(&key, None, None);
    assert_eq!(cpu[0], [0, 0, 0, 255]);
    assert_eq!(gpu.render_tiles_premul8(&doc, &key).unwrap(), cpu);
    let cache = doc.stroke_cache(3).unwrap();
    let cached = gpu
        .render_tiles_premul8_with(&doc, &key, None, Some(&cache))
        .unwrap();
    assert_eq!(cached, cpu, "GPU with LOAD vs ordinary GPU and CPU");
}

#[test]
fn residency_estimate_includes_hidden_slots() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = device() else {
        return;
    };
    let mut doc = Document::new(1, 1, None).unwrap();
    let paint = Tile::filled([1.0; 4]);
    doc.layers = (1..=4)
        .map(|id| {
            let mut layer = Layer::new(id, "paint");
            layer.tiles.insert((0, 0), paint.clone());
            layer.props.visible = id <= 2;
            layer
        })
        .collect();
    gpu.render_tiles_premul8(&doc, &[(0, 0)]).unwrap();
    for layer in &mut doc.layers {
        layer.props.visible = !layer.props.visible;
    }
    let sources = doc.tile_program((0, 0), None).unwrap().sources.len();
    let estimated = gpu.tile_bytes((0, 0), sources);
    gpu.render_tiles_premul8(&doc, &[(0, 0)]).unwrap();
    let actual = gpu.stats().texture_bytes;
    assert!(
        actual <= estimated,
        "atlas estimate {estimated} B, allocated {actual} B"
    );
}

#[test]
fn unchanged_preview_only_tile_stays_resident() {
    use sumi_core::StrokePreview;
    use sumi_core::selection::Tiles;
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = device() else {
        return;
    };
    let doc = Document::new(257, 1, None).unwrap();
    let key = (1, 0);
    let tiles = Tiles::from([(key, Tile::filled([1.0; 4]))]);
    let preview = StrokePreview {
        layer: doc.layers[0].id,
        tiles: &tiles,
        mask: &Default::default(),
    };
    for expected in [1, 0] {
        gpu.render_tiles_to_textures(&doc, &[key], Some(&preview), None)
            .unwrap();
        assert_eq!(
            gpu.stats().uploaded_tiles,
            expected,
            "uploads for identical preview"
        );
    }
}

#[test]
fn atlas_preflight_counts_overlap_and_evicts_hidden_sources_under_pressure() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = device() else { return };
    let keys = [(0, 0), (1, 0)];
    let mut doc = Document::new(257, 1, None).unwrap();
    let tile = Tile::filled([1.0; 4]);
    doc.layers = (1..=3)
        .map(|id| {
            let mut l = Layer::new(id, "paint");
            l.tiles = keys.map(|key| (key, tile.clone())).into();
            l.props.visible = id != 3;
            l
        })
        .collect();
    gpu.render_tiles_to_textures(&doc, &keys, None, None)
        .unwrap();
    doc.layers[0].props.visible = false;
    doc.layers[2].props.visible = true;
    let plans = sumi_gpu::plan_tiles(&doc, &keys, None, None).unwrap();
    let slot = (sumi_core::TILE * sumi_core::TILE * 8) as u64;
    let ample = gpu.prepare_atlases(&doc, None, &plans, u64::MAX).unwrap();
    assert_eq!(ample[&keys[0]], 3 * slot); // {1,2} union {2,3}
    assert_eq!(ample[&keys[1]], 3 * slot);
    let budget = 4 * slot;
    let fitted = gpu.prepare_atlases(&doc, None, &plans, budget).unwrap();
    assert_eq!(fitted.values().sum::<u64>(), budget);
    gpu.render_planned(&doc, &plans).unwrap();
    assert_eq!(gpu.stats().texture_bytes, budget);
    assert_eq!(gpu.stats().uploaded_tiles, 2); // the common layer stays resident
    assert!(matches!(
        gpu.prepare_atlases(&doc, None, &plans, slot),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn preview_only_masks_survive_other_batches() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = device() else { return };
    let keys = [(0, 0), (1, 0)];
    let mut doc = Document::new(257, 1, None).unwrap();
    let layer = &mut doc.layers[0];
    layer.mask = Some(Default::default());
    let tiles = keys.map(|k| (k, Tile::filled([1.0; 4]))).into();
    let mask = keys
        .map(|k| {
            (
                k,
                vec![0.5; sumi_core::TILE * sumi_core::TILE].into_boxed_slice(),
            )
        })
        .into();
    let preview = sumi_core::StrokePreview {
        layer: layer.id,
        tiles: &tiles,
        mask: &mask,
    };
    for (key, uploads) in [(keys[0], 2), (keys[1], 2), (keys[0], 0)] {
        gpu.render_tiles_to_textures(&doc, &[key], Some(&preview), None)
            .unwrap();
        assert_eq!(gpu.stats().uploaded_tiles, uploads);
    }
    gpu.render_tiles_to_textures(&doc, &[], None, None).unwrap();
    assert_eq!(gpu.stats().texture_bytes, 0);
}

#[test]
fn atlas_preflight_uses_the_submitted_load_and_nested_maps() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = device() else { return };
    let keys = [(0, 0)];
    let paint = Tile::filled([0.5, 0.5, 0.5, 1.0]);
    let layer = |id| {
        let mut l = Layer::new(id, "paint");
        l.tiles.insert(keys[0], paint.clone());
        l
    };
    let slot = (sumi_core::TILE * sumi_core::TILE * 8) as u64;
    let mut doc = Document::new(1, 1, None).unwrap();
    doc.layers = (1..=511).map(layer).collect();
    let cache = doc.stroke_cache(511).unwrap();
    let plans = sumi_gpu::plan_tiles(&doc, &keys, None, Some(&cache)).unwrap();
    let bytes = gpu.prepare_atlases(&doc, None, &plans, 256 << 20).unwrap();
    assert_eq!(bytes[&keys[0]], 2 * slot);
    gpu.render_planned(&doc, &plans).unwrap();
    assert_eq!(gpu.stats().texture_bytes, 2 * slot);
    gpu.clear_cache();

    let multiply = |id| {
        let mut l = layer(id);
        l.props.blend = BlendMode::Multiply;
        l
    };
    doc.layers = vec![
        Layer::folder(4, "inner", vec![layer(1), multiply(2)]),
        multiply(3),
    ];
    let cache = doc.stroke_cache(1).unwrap();
    let plans = sumi_gpu::plan_tiles(&doc, &keys, None, Some(&cache)).unwrap();
    assert_eq!(doc.tile_program(keys[0], None).unwrap().sources.len(), 3);
    assert!(matches!(
        gpu.prepare_atlases(&doc, None, &plans, 5 * slot),
        Err(Error::Unsupported(_))
    ));
    let bytes = gpu.prepare_atlases(&doc, None, &plans, 7 * slot).unwrap();
    assert_eq!(bytes[&keys[0]], 7 * slot);
    gpu.render_planned(&doc, &plans).unwrap();
    assert_eq!(gpu.stats().texture_bytes, 7 * slot);
}
