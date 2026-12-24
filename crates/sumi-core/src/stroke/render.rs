//! Whole-stroke rendering entry points.

use super::*;

/// Paint a whole stroke onto a copy of `layer`'s tiles and return the
/// replacement tiles (fully transparent ones included).
pub fn render(
    layer: &Layer,
    brush: &BrushParams,
    points: &[StrokePoint],
    width: u32,
    height: u32,
) -> Result<HashMap<TileKey, Tile>> {
    render_limited(layer, brush, points, width, height, Arc::new(Mask::new()))
}

/// [`render`] limited by a selection (see [`StrokeBuilder::with_selection`]).
pub fn render_limited(
    layer: &Layer,
    brush: &BrushParams,
    points: &[StrokePoint],
    width: u32,
    height: u32,
    selection: Arc<Mask>,
) -> Result<HashMap<TileKey, Tile>> {
    if points.is_empty() {
        return Err(Error::Invalid("a stroke needs at least one point".into()));
    }
    let mut builder =
        StrokeBuilder::new(brush.clone(), width, height)?.with_selection(selection.clone());
    for &p in points {
        builder.push(layer, p)?;
    }
    builder.finish(layer);
    Ok(builder.into_tiles())
}

/// What a whole stroke produced: replacement tiles for the layer's pixels
/// or for its mask.
pub enum Rendered {
    Pixels(HashMap<TileKey, Tile>),
    Mask(HashMap<TileKey, Box<[f32]>>),
}

/// [`render_limited`] on the layer's pixels or on its mask.
pub fn render_target(
    layer: &Layer,
    brush: &BrushParams,
    points: &[StrokePoint],
    (width, height): (u32, u32),
    selection: Arc<Mask>,
    target: Target,
    symmetry: Option<Symmetry>,
) -> Result<Rendered> {
    if points.is_empty() {
        return Err(Error::Invalid("a stroke needs at least one point".into()));
    }
    let mut builder = StrokeBuilder::new(brush.clone(), width, height)?
        .with_selection(selection.clone())
        .with_symmetry(symmetry);
    match target {
        Target::Mask => {
            refuse_mask_effect(brush)?;
            builder = builder.on_mask();
        }
        Target::Selection => {
            builder = builder.on_selection(selection);
        }
        Target::Pixels => {}
    }
    for (i, &p) in points.iter().enumerate() {
        builder.push(layer, p)?;
        if i == 0 {
            builder.check_stroke(points)?;
        }
    }
    builder.finish(layer);
    Ok(match target {
        Target::Pixels => Rendered::Pixels(builder.tiles),
        Target::Mask | Target::Selection => Rendered::Mask(builder.mask_tiles),
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{paint, pt};
    use super::*;

    #[test]
    fn soft_push_matches_reference() {
        let tools = [
            ToolKind::Pencil,
            ToolKind::Airbrush,
            ToolKind::Brush,
            ToolKind::Marker,
            ToolKind::Eraser,
            ToolKind::EffectPen,
        ];
        let mut seed = 0x6912_dab5u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed >> 8
        };
        // Transparent missing tiles next to populated tiles, in both axes.
        let (width, height) = (273, 267);
        let mut layer = Layer::new(1, "base");
        let mut layer_mask = crate::layer::LayerMask::new();
        let mut selection = Mask::new();
        for y in 0..256 {
            for x in 0..256 {
                let a = (next() % 32769) as f32 / 32768.0;
                layer.set_pixel(x, y, [a * 0.3, a, a * 0.125, a]);
                layer_mask.hide_mut().set(x, y, a);
                selection.set(x, y, [0.0, a, 1.0][(x + y) as usize % 3]);
            }
        }
        layer.mask = Some(layer_mask);
        let selection = Arc::new(selection);
        for case in 0..360 {
            let tool = tools[case % tools.len()];
            let group = case / tools.len();
            let size = match group % 12 {
                0 => 1.0,
                1 => 5.0,
                2 => 19.999,
                3 => 20.0,
                4 => 150.0,
                5 => 500.0,
                6 => 1000.0,
                _ => 1.0 + (next() % 7993) as f32 / 8.0,
            };
            let mut brush = BrushParams {
                size,
                hardness: [0.0, 0.5, 0.85, 1.0, (next() % 101) as f32 / 100.0][group % 5],
                spacing: [0.0, 0.02, 0.3, 1.0, 2.0][next() as usize % 5],
                density: [0.0, 0.00001, 0.125, 0.8, 1.0][next() as usize % 5],
                min_size: (next() % 17) as f32 / 16.0,
                size_by_pressure: next() & 1 != 0,
                density_by_pressure: next() & 1 != 0,
                color: crate::Color([next() as u8, next() as u8, next() as u8]),
                blend: [
                    crate::BlendMode::Normal,
                    crate::BlendMode::Multiply,
                    crate::BlendMode::Shine,
                ][next() as usize % 3],
                ..tool.preset()
            };
            let strength = (next() % 101) as f32 / 100.0;
            let (blot, texture, paper) = match group % 7 {
                0..=2 => (0.0, 0.0, false),
                3 => (0.0, 1.0, true),
                4 => (1.0, 0.0, false),
                5 => (strength, strength, true),
                _ => (0.0, strength, false),
            };
            brush.details.sharp_blot = Some(group.is_multiple_of(2));
            if tool == ToolKind::Brush && group.is_multiple_of(2) {
                brush.blending = 0.0;
                brush.dilution = 0.0;
            }
            let bristles = group % 12 == 7;
            if bristles {
                brush.shape = Some(crate::brush::BrushShape {
                    kind: ShapeKind::Bristle,
                    name: "tufts".into(),
                    strength: 1.0,
                    scale: 100,
                    bristle: Bristle::default(),
                });
            }
            if group % 12 == 8 {
                brush.details.image_shape = true;
                brush.scatter = Some(Box::default());
            }
            let symmetry = match group % 4 {
                0 => Some(Symmetry::Line {
                    center: [136.5, 133.25],
                    angle: 0.43,
                }),
                1 => Some(Symmetry::Point {
                    center: [136.5, 133.25],
                    angle: 0.2,
                    divisions: 2,
                    mirror: false,
                }),
                _ => None,
            };
            layer.props.locks.alpha = next() % 3 == 0;
            let selected = next() & 1 != 0;
            let target = next() % 5;
            let builder = || {
                let mut b = StrokeBuilder::new(brush.clone(), width, height)
                    .unwrap()
                    .with_symmetry(symmetry);
                b.grain_ready = true;
                b.grain = Grain::test_pattern(blot, texture, paper);
                if bristles {
                    b.bristle = Some(Arc::new(vec![(-0.2, 0.3), (0.1, -0.7), (0.55, 0.2)]));
                }
                if brush.details.image_shape {
                    b.stamp = Some(Arc::new(Stamp::from_texture(&crate::texture::Texture {
                        width: 3,
                        height: 2,
                        gray: vec![0, 190, 255, 230, 71, 0],
                    })));
                }
                if selected {
                    b = b.with_selection(selection.clone());
                }
                match target {
                    0 => b.on_selection(selection.clone()),
                    1 => b.on_mask(),
                    _ => b,
                }
            };
            let (mut actual, mut reference) = (builder(), builder());
            let x = [-8.25, 0.5, 127.0, 255.75, 274.0][next() as usize % 5];
            let y = [-5.0, 1.5, 255.5, 267.75][next() as usize % 4];
            let dx = (next() % 141) as f32 / 4.0 - 16.0;
            for (i, (x, y)) in [(x, y), (x + dx, y + 2.25), (x, y), (x, y), (x, y)]
                .into_iter()
                .enumerate()
            {
                let mut p = pt(x, y);
                p.pressure = [0.0, (next() % 257) as f32 / 256.0, 1.0][(group + i) % 3];
                let push = |b: &mut StrokeBuilder| {
                    if i == 4 {
                        b.finish(&layer)
                    } else {
                        b.push(&layer, p).unwrap()
                    }
                };
                push(&mut actual);
                binary::tests::REFERENCE.set(true);
                push(&mut reference);
                binary::tests::REFERENCE.set(false);
                assert_eq!(
                    actual.take_dirty(),
                    reference.take_dirty(),
                    "dirty {case}/{i}"
                );
                assert!(
                    actual.hard_mask.tiles == reference.hard_mask.tiles,
                    "hard mask {case}/{i}"
                );
                assert!(
                    actual.mask.tiles == reference.mask.tiles,
                    "coverage {case}/{i}"
                );
                assert!(actual.tiles == reference.tiles, "RGBA {case}/{i}");
                assert_eq!(actual.mask_tiles.len(), reference.mask_tiles.len());
                for (key, tile) in &actual.mask_tiles {
                    assert!(
                        tile.iter()
                            .zip(&reference.mask_tiles[key][..])
                            .all(|(a, b)| a.to_bits() == b.to_bits()),
                        "mask {case}/{i}"
                    );
                }
            }
        }
    }

    #[test]
    fn pressure_shrinks_the_line() {
        let brush = BrushParams {
            size: 20.0,
            ..Default::default()
        };
        let pts = [
            pt(10.0, 50.0),
            StrokePoint {
                x: 90.0,
                y: 50.0,
                pressure: 0.1,
                tip_angle: None,
            },
        ];
        let mut layer = Layer::new(1, "t");
        paint(&mut layer, &brush, &pts, 100, 100);
        assert!(layer.pixel(12, 44)[3] > 0.9, "thick end");
        assert_eq!(layer.pixel(88, 44)[3], 0.0, "thin end");
    }

    #[test]
    fn strokes_are_clipped_to_the_canvas() {
        let brush = BrushParams {
            size: 50.0,
            ..Default::default()
        };
        let layer = Layer::new(1, "t");
        let tiles = render(&layer, &brush, &[pt(0.0, 0.0), pt(5.0, 5.0)], 10, 10).unwrap();
        assert_eq!(tiles.keys().copied().collect::<Vec<_>>(), vec![(0, 0)]);
        assert_eq!(tiles[&(0, 0)].get(20, 5)[3], 0.0);
        assert!(tiles[&(0, 0)].get(5, 5)[3] > 0.5);
    }

    #[test]
    fn eraser_removes_paint() {
        let mut layer = Layer::new(1, "t");
        let pen = BrushParams {
            size: 8.0,
            ..Default::default()
        };
        paint(&mut layer, &pen, &[pt(5.0, 5.0), pt(8.0, 5.0)], 20, 20);
        assert!(!layer.tiles.is_empty());
        let eraser = BrushParams {
            size: 30.0,
            hardness: 1.0,
            ..ToolKind::Eraser.preset()
        };
        paint(
            &mut layer,
            &eraser,
            &[pt(-20.0, 5.0), pt(40.0, 5.0)],
            20,
            20,
        );
        // like SAI's integer pipeline, a full-density eraser leaves an
        // invisible remainder (well under one 8-bit step)
        let left = layer.tiles[&(0, 0)]
            .to_f32()
            .iter()
            .map(|p| p[3])
            .fold(0.0, f32::max);
        assert!(left < 1.0 / 255.0, "{left}");
    }

    /// Incremental building (looking at the tiles between points) gives the
    /// same tiles as one-shot rendering, and the dirty sets cover them.
    #[test]
    fn incremental_builder_matches_one_shot_render() {
        let mut base = Layer::new(1, "t");
        for y in 0..300 {
            for x in 100..140 {
                base.set_pixel(x, y, [0.8, 0.1, 0.1, 1.0]);
            }
        }
        let pts: Vec<StrokePoint> = (0..40)
            .map(|i| StrokePoint {
                x: 5.0 + i as f32 * 7.3,
                y: 150.0 + (i as f32 * 0.4).sin() * 60.0,
                pressure: (i as f32 / 39.0),
                tip_angle: None,
            })
            .collect();
        for tool in ToolKind::ALL {
            let brush = BrushParams {
                size: 24.0,
                ..tool.preset()
            };
            let one_shot = render(&base, &brush, &pts, 320, 300).unwrap();
            let mut b = StrokeBuilder::new(brush, 320, 300).unwrap();
            let mut dirty = HashSet::new();
            for &p in &pts {
                b.push(&base, p).unwrap();
                dirty.extend(b.take_dirty());
            }
            b.finish(&base);
            dirty.extend(b.take_dirty());
            let inc = b.into_tiles();
            let keys: HashSet<_> = one_shot.keys().copied().collect();
            assert!(!keys.is_empty(), "{tool:?}");
            assert_eq!(keys, inc.keys().copied().collect(), "{tool:?}");
            assert_eq!(keys, dirty, "{tool:?}: dirty set covers the touched tiles");
            for k in keys {
                assert!(one_shot[&k] == inc[&k], "{tool:?} tile {k:?}");
            }
        }
    }

    #[test]
    fn rejects_bad_parameters() {
        let layer = Layer::new(1, "t");
        let bad = BrushParams {
            size: 0.0,
            ..Default::default()
        };
        assert!(render(&layer, &bad, &[pt(1.0, 1.0)], 10, 10).is_err());
        assert!(render(&layer, &BrushParams::default(), &[], 10, 10).is_err());
        let nan = StrokePoint {
            x: f32::NAN,
            y: 0.0,
            pressure: 1.0,
            tip_angle: None,
        };
        assert!(render(&layer, &BrushParams::default(), &[nan], 10, 10).is_err());
    }

    #[test]
    fn a_tap_without_movement_draws_nothing_wrong() {
        // a tap with falling pressure must not produce NaN or panic
        let brush = BrushParams {
            size: 30.0,
            size_by_pressure: false,
            density_by_pressure: true,
            ..Default::default()
        };
        let pts: Vec<StrokePoint> = [0.8f32, 0.5, 0.2, 0.0]
            .iter()
            .map(|&p| StrokePoint {
                x: 10.0,
                y: 10.0,
                pressure: p,
                tip_angle: None,
            })
            .collect();
        let mut layer = Layer::new(1, "t");
        paint(&mut layer, &brush, &pts, 64, 64);
        assert!(layer.pixel(10, 10)[3] > 0.0);
        assert_eq!(layer.pixel(63, 63), [0.0; 4]);
        assert!(
            layer.tiles[&(0, 0)]
                .to_f32()
                .iter()
                .all(|p| p.iter().all(|c| c.is_finite()))
        );
    }
}
