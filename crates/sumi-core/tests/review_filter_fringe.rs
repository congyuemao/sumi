use sumi_core::command::Dirty;
use sumi_core::layer::Fringe;
use sumi_core::outline::Position;
use sumi_core::{Color, Command, Document, Editor};

#[test]
fn review_outline_invalidates_neighbor_with_water_fringe() {
    let mut doc = Document::new(280, 16, None).unwrap();
    let layer = &mut doc.layers[0];
    let id = layer.id;
    layer.props.fringe = Some(Fringe {
        kind: "watr".into(),
        width: 4,
        strength: 100,
    });
    for y in 0..16 {
        for x in 0..256 {
            layer.set_pixel(x, y, [0.7, 0.4, 0.2, 1.0]);
        }
    }
    let mut editor = Editor::new(doc);
    let left = (0, 0);
    let before = editor.document().render_tile_rgba8(left, None);
    let _ = editor.take_dirty();

    let cmd = Command::Outline {
        layer: id,
        color: Color::WHITE,
        width: 8.0,
        position: Position::Outside,
        canvas_border: false,
    };
    let source = editor.effect_source(&cmd).unwrap();
    let effect = source.compute(cmd.clone()).unwrap();
    assert_eq!(
        source.document().raster(id).unwrap().tiles.get(&left),
        effect.tiles().get(&left)
    );
    editor.apply_prepared(cmd, effect).unwrap();
    let after = editor.document().render_tile_rgba8(left, None);
    assert!(
        before != after,
        "the outline must change the composited left tile"
    );
    let dirty = editor.take_dirty();
    assert!(
        matches!(&dirty, Dirty::All)
            || matches!(&dirty, Dirty::Tiles(keys) if keys.contains(&left)),
        "the composited fringe changed on (0, 0), but dirty was {dirty:?}"
    );
    editor.undo().unwrap();
    assert_eq!(before, editor.document().render_tile_rgba8(left, None));
    assert!(
        matches!(editor.take_dirty(), Dirty::Tiles(keys) if keys.contains(&left) && keys.contains(&(1, 0)))
    );
}

#[test]
fn binary_hit_coverage_matches_composited_alpha() {
    use sumi_core::layer::{BinaryColor, LayerMask};
    let mut doc = Document::new(4, 1, None).unwrap();
    let layer = &mut doc.layers[0];
    layer.props.binary = Some(BinaryColor {
        threshold: 50,
        extra: 0,
    });
    for (x, alpha) in [0.25, 0.5, 0.75, 1.0].into_iter().enumerate() {
        layer.set_pixel(x as i32, 0, [alpha; 4]);
    }
    let mut mask = LayerMask::new();
    mask.hide_mut().set(3, 0, 1.);
    layer.mask = Some(mask);
    let displayed = doc.render_rgba8();
    for (x, expected) in [false, false, true, false].into_iter().enumerate() {
        assert_eq!(displayed[x * 4 + 3] > 0, expected);
        assert_eq!(doc.raster_covers(&doc.layers[0], x as i32, 0), expected);
    }
}
