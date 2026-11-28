use sumi_core::resample::Mode;
use sumi_core::selection::{Mask, Tiles, rect};
use sumi_core::tile::{TILE, Tile};
use sumi_core::transform::drag::{DragSource, DragTarget, source_bounds};
use sumi_core::transform::{Warp, warp_pixels};
use sumi_core::{Document, Fringe, Layer, StrokePreview};

#[test]
fn clipping_change_invalidates_new_base() {
    use sumi_core::{Command, Dirty, Editor};
    let mut doc = Document::new(1, 1, None).unwrap();
    let mut red = Layer::new(1, "red base");
    red.tiles.insert((0, 0), Tile::filled([1.0, 0.0, 0.0, 1.0]));
    let empty = Layer::new(2, "empty base");
    let mut blue = Layer::new(3, "blue clip");
    blue.props.clipping = true;
    blue.tiles
        .insert((0, 0), Tile::filled([0.0, 0.0, 1.0, 1.0]));
    doc.layers = vec![red, empty, blue];
    let mut editor = Editor::new(doc);
    editor.take_dirty();
    let render = |editor: &Editor| editor.document().render_tile_rgba8((0, 0), None);
    assert_eq!(render(&editor), [255, 0, 0, 255]);
    let change: Command =
        serde_json::from_str(r#"{"op":"set_layer","layer":2,"clipping":true}"#).unwrap();
    editor.apply(change).unwrap();
    assert_eq!(render(&editor), [0, 0, 255, 255]);
    let dirty = editor.take_dirty();
    let redraw = match &dirty {
        Dirty::All => true,
        Dirty::Tiles(keys) => keys.contains(&(0, 0)),
        Dirty::Nothing => false,
    };
    assert!(redraw, "red became blue at (0,0), dirty={dirty:?}");
}

#[test]
fn shift_at_last_signed_tile_matches_reference() {
    use sumi_core::tile::TILE_I32;
    use sumi_core::transform::{shift_pixels, shift_slow};

    // Shifting only eight pixels reaches the final i32 tile. The painted
    // pixel and the whole translated source are within the coordinate range.
    let key = (i32::MAX.div_euclid(TILE_I32) - 1, 0);
    let mut tile = Tile::transparent();
    tile.set(0, 0, [1.0; 4]);
    let src = Tiles::from([(key, tile)]);
    let sel = Mask::new();
    let reference = shift_slow(&src, &sel, 8, 0);
    assert_eq!(reference.tiles[&key].get(8, 0), [1.0; 4]);
    let actual = shift_pixels(&src, &sel, 8, 0);
    assert_eq!(actual.tiles, reference.tiles);
    assert_eq!(actual.touched, reference.touched);
}

#[test]
fn cpu_map_inside_folder_preserves_parent_threshold() {
    use sumi_core::BlendMode;
    let gray_layer = |id, level: u16| {
        let c = f32::from(level) / 32768.0;
        let mut layer = Layer::new(id, "gray");
        layer.tiles.insert((0, 0), Tile::filled([c, c, c, 1.0]));
        layer
    };
    let active = gray_layer(1, 24430);
    let mut multiply = gray_layer(2, 21533);
    multiply.props.blend = BlendMode::Multiply;
    multiply.props.opacity = 0.84;
    let mut folder = Layer::folder(3, "isolated", vec![active, multiply]);
    folder.props.pass_through = false;
    let mut threshold = gray_layer(4, 15374);
    threshold.props.blend = BlendMode::HardMix;
    let mut doc = Document::new(1, 1, None).unwrap();
    doc.layers = vec![folder, threshold];
    let cache = doc.stroke_cache(1).unwrap();
    let render = |cache| doc.render_tiles_premul8(&[(0, 0)], None, cache).remove(0);
    let expected = render(None);
    assert_eq!(expected, [255; 4]);
    assert_eq!(render(Some(&cache)), expected, "CPU affine map vs full CPU");
}

#[test]
fn right_of_canvas_tile_returns_empty_bytes() {
    let doc = Document::new(5, 5, None).unwrap();
    let out = doc.render_tiles_premul8(&[(1, 0)], None, None);
    assert_eq!(out, vec![Vec::<u8>::new()]);
    let keys = [(1, 0), (0, 0), (0, 1), (1, 0)];
    let cache = doc.stroke_cache(doc.layers[0].id).unwrap();
    for cache in [None, Some(&cache)] {
        let tiles = doc.render_tiles_premul8(&keys, None, cache);
        assert_eq!(
            tiles.iter().map(Vec::len).collect::<Vec<_>>(),
            [0, 100, 0, 0]
        );
    }
}

#[test]
fn second_bottom_clipping_layer_shows_its_preview() {
    let mut doc = Document::new(1, 1, None).unwrap();
    let mut bottom = Layer::new(1, "bottom clip");
    bottom.props.clipping = true;
    let mut active = Layer::new(2, "active clip");
    active.props.clipping = true;
    active
        .tiles
        .insert((0, 0), Tile::filled([1.0, 0.0, 0.0, 1.0]));
    doc.layers = vec![bottom, active];
    let tiles = Tiles::from([((0, 0), Tile::filled([0.0, 0.0, 1.0, 1.0]))]);
    let preview = StrokePreview {
        layer: 2,
        tiles: &tiles,
        mask: &Default::default(),
    };
    let cache = doc.stroke_cache(2).unwrap();
    let render = |cache| {
        doc.render_tiles_premul8(&[(0, 0)], Some(&preview), cache)
            .remove(0)
    };
    let expected = render(None);
    assert_eq!(expected, [0, 0, 255, 255]);
    assert_eq!(render(Some(&cache)), expected, "cached vs full preview");
    let program = doc
        .tile_program_cached((0, 0), Some(&preview), &cache)
        .unwrap();
    assert!(program.sources.iter().any(|s| matches!(s.data,
        sumi_core::document::SourceData::Pixels(t) if t.shares_pixels(&tiles[&(0,0)]))));
}

#[test]
fn threshold_above_ancestor_uses_plain_program_at_every_level() {
    use sumi_core::BlendMode;
    let paint = Tile::filled([0.5, 0.5, 0.5, 1.0]);
    let layer = |id| {
        let mut l = Layer::new(id, "gray");
        l.tiles.insert((0, 0), paint.clone());
        l
    };
    let mut multiply = layer(3);
    multiply.props.blend = BlendMode::Multiply;
    let inner = Layer::folder(4, "inner", vec![layer(1), layer(2), multiply]);
    let outer = Layer::folder(5, "outer", vec![inner]);
    let mut reader = Layer::folder(7, "pass", vec![layer(6)]);
    reader.props.pass_through = true;
    let mut doc = Document::new(1, 1, None).unwrap();
    doc.layers = vec![outer, reader];
    for mode in [
        BlendMode::HardMix,
        BlendMode::TsHardMix,
        BlendMode::DarkerColor,
        BlendMode::LighterColor,
    ] {
        doc.layer_mut(6).unwrap().props.blend = mode;
        let cache = doc.stroke_cache(2).unwrap();
        let plain = doc.tile_program((0, 0), None).unwrap();
        let cached = doc.tile_program_cached((0, 0), None, &cache).unwrap();
        assert_eq!(cached.ops, plain.ops, "{mode:?}");
        let keys = [(0, 0)];
        assert_eq!(
            doc.render_tiles_premul8(&keys, None, Some(&cache)),
            doc.render_tiles_premul8(&keys, None, None)
        );
    }
    doc.layer_mut(6).unwrap().props.visible = false;
    let cache = doc.stroke_cache(2).unwrap();
    assert!(
        doc.tile_program_cached((0, 0), None, &cache)
            .unwrap()
            .ops
            .iter()
            .any(|op| matches!(op, sumi_core::document::Op::Map { .. }))
    );
    // The property slider reuses a cache across edits of the active layer.
    doc.layer_mut(2).unwrap().props.blend = BlendMode::HardMix;
    assert_eq!(
        doc.tile_program_cached((0, 0), None, &cache).unwrap().ops,
        doc.tile_program((0, 0), None).unwrap().ops
    );
}

#[test]
fn drag_clips_partial_block_at_canvas_edge() {
    let mut tile = Tile::transparent();
    for y in 0..4 {
        for x in 0..4 {
            tile.set(x, y, [1.0; 4]);
        }
    }
    let src = Tiles::from([((0, 0), tile)]);
    let sel = Mask::new();
    let target = DragTarget::Warp(Warp::Affine([1.0, 0.0, 2.0, 0.0, 1.0, 2.0]));
    let bounds = source_bounds(&src, &sel, target).unwrap();
    let frame = DragSource::new(&src, &sel, bounds).render(target, 1, Mode::Nearest, (5, 5));
    let output = &frame.tiles[&(0, 0)];
    assert_eq!(output.get(4, 4), [1.0; 4]);
    assert_eq!(output.get(5, 5), [0.0; 4], "outside the 5x5 canvas");
}

#[test]
fn nearest_drag_with_negative_source_origin() {
    let mut negative = Tile::transparent();
    negative.set(TILE - 4, 0, [1.0; 4]);
    negative.set(TILE - 1, 0, [1.0, 0.0, 0.0, 1.0]);
    let mut positive = Tile::transparent();
    positive.set(0, 0, [0.0, 0.0, 1.0, 1.0]);
    let src = Tiles::from([((-1, 0), negative), ((0, 0), positive)]);
    let sel = Mask::new();
    let warp = Warp::Affine([1.0, 0.0, 0.5000000000000001, 0.0, 1.0, 0.0]);
    let target = DragTarget::Warp(warp);
    let bounds = source_bounds(&src, &sel, target).unwrap();
    let frame = DragSource::new(&src, &sel, bounds).render(target, 0, Mode::Nearest, (3, 1));
    let exact = warp_pixels(&src, &sel, warp, Mode::Nearest);
    assert_eq!(
        frame.tiles[&(0, 0)].get(0, 0),
        exact.tiles[&(0, 0)].get(0, 0),
        "drag vs exact at (0,0)"
    );
}

#[test]
fn water_fringe_needs_neighbor_redraw() {
    let mut doc = Document::new(512, 32, None).unwrap();
    let l = &mut doc.layers[0];
    l.props.fringe = Some(Fringe {
        kind: "watr".into(),
        width: 15,
        strength: 100,
    });
    let paint = Tile::filled([0.25, 0.25, 0.25, 1.0]);
    l.tiles = Tiles::from([((0, 0), paint.clone()), ((1, 0), paint)]);
    let sel = rect(244.0, 0.0, 254.0, 32.0);
    let target = DragTarget::Warp(Warp::Affine([1.0, 0.0, -20.0, 0.0, 1.0, 0.0]));
    let bounds = source_bounds(&l.tiles, &sel, target).unwrap();
    let frame = DragSource::new(&l.tiles, &sel, bounds).render(target, 0, Mode::Nearest, (512, 32));
    let preview = StrokePreview {
        layer: l.id,
        tiles: &frame.tiles,
        mask: &Default::default(),
    };
    let neighbor = (1, 0);
    let render = |preview| doc.render_tiles_premul8(&[neighbor], preview, None)[0][..4].to_vec();
    let old = render(None);
    let new = render(Some(&preview));
    assert_ne!(old, new, "the unchanged neighbor's composite must change");
    // Replacements and screen damage have different meanings. canvas_view
    // currently forwards the former, leaving the changed composite stale.
    let damage = doc.composite_damage(preview.layer, frame.touched.iter().copied());
    eprintln!(
        "neighbor {neighbor:?} changed {old:?} -> {new:?}, replacements {:?}",
        frame.touched
    );
    assert!(
        damage.contains(&neighbor),
        "water-fringe damage must include the changed neighbor"
    );
}
