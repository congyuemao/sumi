//! Tests for the selection, selection-limited painting, pixel-moving and
//! canvas commands: each is applied, checked, undone (restoring pixels,
//! canvas size and selection exactly) and redone.

use std::collections::HashMap;

use super::*;
use crate::brush::ToolKind;
use crate::gridwarp::GridKind;
use crate::selection::pixel;
use crate::tile::Px;

/// Everything a command may change.
#[derive(Debug, PartialEq)]
struct State {
    size: (u32, u32),
    layers: Vec<(LayerId, HashMap<TileKey, Tile>)>,
    selection: Mask,
}

fn state(ed: &Editor) -> State {
    let d = ed.document();
    State {
        size: (d.width, d.height),
        layers: d.layers.iter().map(|l| (l.id, l.tiles.clone())).collect(),
        selection: d.selection().clone(),
    }
}

#[test]
fn feather_two_distant_points_touches_only_their_neighborhoods() {
    let mut mask = Mask::new();
    mask.set(8, 8, 1.0);
    mask.set(99_990, 99_990, 1.0);
    let result = super::effects::feather(&mask, 1.0, (100_000, 100_000));
    assert_eq!(result.tiles.len(), 2);
    assert!(result.get(9, 8) > 0.0);
    assert_eq!(result.get(9, 8), result.get(99_991, 99_990));
}

/// Apply `cmd`, then undo (everything as before) and redo (everything as
/// after). Returns the state after the command.
fn roundtrip(ed: &mut Editor, cmd: Command) -> State {
    let label = cmd.label();
    let before = state(ed);
    ed.apply(cmd).unwrap();
    let after = state(ed);
    assert_eq!(ed.undo().unwrap(), label);
    assert!(state(ed) == before, "{label}: undo restores everything");
    ed.redo().unwrap();
    assert!(state(ed) == after, "{label}: redo re-applies");
    after
}

fn editor(w: u32, h: u32) -> (Editor, LayerId) {
    let doc = Document::new(w, h, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    (Editor::new(doc), id)
}

/// An editor whose first layer has `paint` at the given pixels.
fn editor_with(w: u32, h: u32, paint: &[((i32, i32), Px)]) -> (Editor, LayerId) {
    let mut doc = Document::new(w, h, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    for &((x, y), p) in paint {
        doc.layers[0].set_pixel(x, y, p);
    }
    (Editor::new(doc), id)
}

fn layer_px(ed: &Editor, id: LayerId, x: i32, y: i32) -> Px {
    ed.document().layer(id).unwrap().pixel(x, y)
}

fn sel(ed: &Editor, x: i32, y: i32) -> f32 {
    ed.document().selection().get(x, y)
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64, combine: Combine) -> Command {
    Command::SelectRect {
        x0,
        y0,
        x1,
        y1,
        combine,
    }
}

fn simple_transform(layer: LayerId) -> Command {
    Command::TransformLayer {
        layer,
        matrix: None,
        scale_x: None,
        scale_y: None,
        rotate_degrees: None,
        translate_x: None,
        translate_y: None,
        center: None,
        nodes: Vec::new(),
        keep_line_width: false,
        mode: Mode::Nearest,
    }
}

const RED: Px = [1.0, 0.0, 0.0, 1.0];
const BLUE: Px = [0.0, 0.0, 1.0, 1.0];

fn pts(xy: &[(f32, f32)]) -> Vec<StrokePoint> {
    xy.iter()
        .map(|&(x, y)| StrokePoint {
            x,
            y,
            pressure: 1.0,
            tip_angle: None,
        })
        .collect()
}

// ---- selection ----

#[test]
fn ellipse_command_combines_coverage_and_roundtrips_history() {
    let (mut ed, _) = editor(30, 20);
    let area = crate::selection::ellipse([5.0, 2.0, 25.0, 18.0], true, [0, 0, 30, 20]);
    for combine in [
        Combine::Replace,
        Combine::Add,
        Combine::Subtract,
        Combine::Intersect,
    ] {
        ed.apply(rect(0.0, 0.0, 15.5, 20.0, Combine::Replace))
            .unwrap();
        let mut expected = ed.document().selection().clone();
        expected.combine(&area, combine);
        let command = Command::SelectEllipse {
            x0: 25.0,
            y0: 18.0,
            x1: 5.0,
            y1: 2.0,
            combine,
            antialias: true,
        };
        assert!(command.is_selection());
        let serialized = serde_json::to_value(&command).unwrap();
        assert_eq!(serialized["op"], "select_ellipse");
        let after = roundtrip(&mut ed, serde_json::from_value(serialized).unwrap());
        assert_eq!(after.selection, expected);
    }
    let default_aa: Command = serde_json::from_value(serde_json::json!({
        "op":"select_ellipse", "x0":5, "y0":2, "x1":25, "y1":18
    }))
    .unwrap();
    assert_eq!(roundtrip(&mut ed, default_aa).selection, area);
    assert!(
        ed.apply(Command::SelectEllipse {
            x0: f64::INFINITY,
            y0: 0.0,
            x1: 1.0,
            y1: 1.0,
            combine: Combine::Replace,
            antialias: true,
        })
        .is_err()
    );
}

#[test]
fn select_rect_combines_and_stays_inside_the_canvas() {
    let (mut ed, _) = editor(300, 200);
    roundtrip(&mut ed, rect(10.0, 10.0, 50.0, 40.0, Combine::Replace));
    assert_eq!(ed.document().selection_bounds(), Some((10, 10, 50, 40)));
    assert_eq!(
        (sel(&ed, 10, 10), sel(&ed, 49, 39), sel(&ed, 50, 39)),
        (1.0, 1.0, 0.0)
    );
    roundtrip(&mut ed, rect(40.0, 10.0, 80.0, 40.0, Combine::Add));
    assert_eq!(ed.document().selection_bounds(), Some((10, 10, 80, 40)));
    roundtrip(&mut ed, rect(0.0, 0.0, 20.0, 200.0, Combine::Subtract));
    assert_eq!(ed.document().selection_bounds(), Some((20, 10, 80, 40)));
    roundtrip(&mut ed, rect(70.0, 0.0, 500.0, 500.0, Combine::Intersect));
    assert_eq!(ed.document().selection_bounds(), Some((70, 10, 80, 40)));
    // corners in any order, beyond the canvas: cut at the edge
    roundtrip(
        &mut ed,
        rect(1000.0, 1000.0, 250.0, -50.0, Combine::Replace),
    );
    assert_eq!(ed.document().selection_bounds(), Some((250, 0, 300, 200)));
    // fractional edges select partly
    roundtrip(&mut ed, rect(10.5, 0.0, 20.0, 5.0, Combine::Replace));
    assert_eq!((sel(&ed, 10, 2), sel(&ed, 11, 2)), (0.5, 1.0));
    assert!(
        ed.apply(rect(f64::NAN, 0.0, 1.0, 1.0, Combine::Replace))
            .is_err()
    );
}

#[test]
fn select_polygon_with_and_without_antialiasing() {
    let (mut ed, _) = editor(100, 100);
    let tri = vec![[10.0, 10.0], [90.0, 10.0], [10.0, 90.0]];
    roundtrip(
        &mut ed,
        Command::SelectPolygon {
            points: tri.clone(),
            combine: Combine::Replace,
            antialias: true,
        },
    );
    assert_eq!(sel(&ed, 20, 20), 1.0);
    assert_eq!(sel(&ed, 80, 80), 0.0);
    let soft = ed.document().selection().tiles[&(0, 0)]
        .iter()
        .any(|&v| v > 0.0 && v < 1.0);
    assert!(soft, "the diagonal edge is antialiased");
    roundtrip(
        &mut ed,
        Command::SelectPolygon {
            points: tri,
            combine: Combine::Replace,
            antialias: false,
        },
    );
    assert!(
        ed.document().selection().tiles[&(0, 0)]
            .iter()
            .all(|&v| v == 0.0 || v == 1.0)
    );
    // a huge lasso around the canvas selects all of it, nothing beyond
    roundtrip(
        &mut ed,
        Command::SelectPolygon {
            points: vec![[-1e7, -1e7], [1e7, -1e7], [0.0, 1e7]],
            combine: Combine::Replace,
            antialias: true,
        },
    );
    assert_eq!(ed.document().selection_bounds(), Some((0, 0, 100, 100)));
    assert!(
        ed.apply(Command::SelectPolygon {
            points: vec![[0.0, 0.0], [1.0, 1.0]],
            combine: Combine::Replace,
            antialias: true,
        })
        .is_err()
    );
}

#[test]
fn magic_wand_on_a_layer_and_on_the_merged_image() {
    // a red 10×10 square on layer 1, a blue one on layer 2
    let paint: Vec<_> = (0..10)
        .flat_map(|y| (0..10).map(move |x| ((20 + x, 20 + y), RED)))
        .collect();
    let (mut ed, base) = editor_with(100, 60, &paint);
    let Outcome::LayerAdded { layer: top } = ed
        .apply(Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!()
    };
    ed.apply(rect(60.0, 20.0, 70.0, 30.0, Combine::Replace))
        .unwrap();
    ed.apply(Command::Fill {
        layer: top,
        color: Color([0, 0, 255]),
        opacity: 1.0,
        target: Target::Pixels,
    })
    .unwrap();
    ed.apply(Command::Deselect).unwrap();
    let wand = |source, x, y, combine| Command::SelectWand {
        mode: Default::default(),
        x,
        y,
        source,
        tolerance: 10,
        gap: 0,
        expand: 0,
        omissions: false,
        antialias: false,
        ignore_selected: false,
        combine,
    };
    roundtrip(
        &mut ed,
        wand(SampleSource::Layer(base), 25.5, 25.5, Combine::Replace),
    );
    assert_eq!(ed.document().selection_bounds(), Some((20, 20, 30, 30)));
    // on the base layer the blue square is not there: the background is one area
    roundtrip(
        &mut ed,
        wand(SampleSource::Layer(base), 65.0, 25.0, Combine::Replace),
    );
    assert_eq!(ed.document().selection_bounds(), Some((0, 0, 100, 60)));
    assert_eq!(sel(&ed, 25, 25), 0.0);
    // the merged image sees both squares
    roundtrip(
        &mut ed,
        wand(SampleSource::Flattened, 65.0, 25.0, Combine::Replace),
    );
    assert_eq!(ed.document().selection_bounds(), Some((60, 20, 70, 30)));
    roundtrip(
        &mut ed,
        wand(SampleSource::Flattened, 25.0, 25.0, Combine::Add),
    );
    assert_eq!(ed.document().selection_bounds(), Some((20, 20, 70, 30)));
    // outside the canvas there is nothing to pick: the selection goes away
    roundtrip(
        &mut ed,
        wand(SampleSource::Flattened, -5.0, 25.0, Combine::Replace),
    );
    assert!(ed.document().selection().tiles.is_empty());
    let mut bad = wand(SampleSource::Flattened, 1.0, 1.0, Combine::Replace);
    if let Command::SelectWand { gap, .. } = &mut bad {
        *gap = 21;
    }
    assert!(ed.apply(bad).is_err());
    assert!(
        ed.apply(wand(SampleSource::Layer(999), 1.0, 1.0, Combine::Replace))
            .is_err()
    );
}

#[test]
fn wand_excludes_search_paths_and_smooths_corners() {
    let (mut ed, id) = editor_with(
        9,
        7,
        &[((3, 3), RED), ((3, 4), RED), ((4, 3), RED), ((4, 4), RED)],
    );
    let wand = |x, y, aa, ignore| Command::SelectWand {
        x,
        y,
        source: SampleSource::Layer(id),
        mode: Default::default(),
        tolerance: 0,
        gap: 0,
        expand: 0,
        omissions: false,
        antialias: aa,
        ignore_selected: ignore,
        combine: Combine::Replace,
    };
    roundtrip(&mut ed, wand(3., 3., true, false));
    assert!(sel(&ed, 3, 3) > 0.0 && sel(&ed, 3, 3) < 1.0);
    roundtrip(&mut ed, wand(3., 3., false, false));
    assert_eq!(sel(&ed, 3, 3), 1.0);
    ed.apply(rect(5., 0., 6., 7., Combine::Replace)).unwrap();
    roundtrip(&mut ed, wand(1., 1., true, true));
    assert_eq!(sel(&ed, 1, 1), 1.0);
    assert_eq!(sel(&ed, 5, 1), 0.0);
    assert_eq!(sel(&ed, 7, 1), 0.0);
}

#[test]
fn bucket_excludes_only_foreground_paint_with_marked_sampling() {
    let paint: Vec<_> = (0..5)
        .map(|y| ((3, y), RED))
        .chain([((1, 1), [0., 0., 1., 1.])])
        .collect();
    let (mut ed, id) = editor_with(7, 5, &paint);
    let fill = |ignore, source| Command::BucketFill {
        layer: id,
        x: 0.,
        y: 0.,
        color: Color([255, 0, 0]),
        source: Some(source),
        mode: Default::default(),
        tolerance: 255,
        gap: 0,
        expand: 0,
        omissions: false,
        antialias: true,
        ignore_filled: ignore,
        opacity: 1.,
    };
    roundtrip(&mut ed, fill(true, SampleSource::Marked));
    assert_eq!(layer_px(&ed, id, 1, 1), RED);
    assert_eq!(layer_px(&ed, id, 5, 2), [0.; 4]);
    ed.undo().unwrap();
    roundtrip(&mut ed, fill(true, SampleSource::Layer(id)));
    assert_eq!(layer_px(&ed, id, 5, 2), RED);
}

#[test]
fn select_all_deselect_invert_grow_shrink() {
    let (mut ed, _) = editor(300, 100);
    roundtrip(&mut ed, Command::SelectAll);
    assert_eq!(ed.document().selection_bounds(), Some((0, 0, 300, 100)));
    roundtrip(&mut ed, Command::Deselect);
    assert!(ed.document().selection().tiles.is_empty());
    assert!(
        ed.apply(Command::GrowSelection {
            pixels: 2,
            grow: true
        })
        .is_err(),
        "nothing to grow"
    );
    // inverting nothing selects everything
    roundtrip(&mut ed, Command::InvertSelection);
    assert_eq!(ed.document().selection_bounds(), Some((0, 0, 300, 100)));
    ed.apply(rect(100.0, 20.0, 200.0, 80.0, Combine::Replace))
        .unwrap();
    roundtrip(&mut ed, Command::InvertSelection);
    assert_eq!((sel(&ed, 150, 50), sel(&ed, 50, 50)), (0.0, 1.0));
    roundtrip(&mut ed, Command::InvertSelection);
    roundtrip(
        &mut ed,
        Command::GrowSelection {
            pixels: 5,
            grow: true,
        },
    );
    assert_eq!(ed.document().selection_bounds(), Some((95, 15, 205, 85)));
    roundtrip(
        &mut ed,
        Command::GrowSelection {
            pixels: 10,
            grow: false,
        },
    );
    assert_eq!(ed.document().selection_bounds(), Some((105, 25, 195, 75)));
    // growing past the canvas edge is cut there
    ed.apply(rect(0.0, 0.0, 10.0, 10.0, Combine::Replace))
        .unwrap();
    ed.apply(Command::GrowSelection {
        pixels: 20,
        grow: true,
    })
    .unwrap();
    assert_eq!(ed.document().selection_bounds().unwrap().0, 0);
    assert!(
        ed.apply(Command::GrowSelection {
            pixels: 0,
            grow: true
        })
        .is_err()
    );
}

#[test]
fn shrink_canvas_border_preserves_only_edges_on_the_canvas() {
    for (border, expected) in [(false, (0, 4, 8, 12)), (true, (2, 4, 8, 10))] {
        let (mut ed, _) = editor(16, 12);
        ed.apply(rect(0.0, 2.0, 10.0, 12.0, Combine::Replace))
            .unwrap();
        let command = Command::ShrinkSelection {
            pixels: 2,
            canvas_border: border,
        };
        let encoded = serde_json::to_string(&command).unwrap();
        roundtrip(&mut ed, serde_json::from_str(&encoded).unwrap());
        assert_eq!(ed.document().selection_bounds(), Some(expected));
    }
}

#[test]
fn shrink_full_soft_and_legacy_selections() {
    let (mut ed, _) = editor(7, 5);
    ed.apply(Command::SelectAll).unwrap();
    roundtrip(
        &mut ed,
        Command::ShrinkSelection {
            pixels: 6,
            canvas_border: false,
        },
    );
    assert_eq!(ed.document().selection_bounds(), Some((0, 0, 7, 5)));
    // The old command (including stored history and MCP requests) erodes
    // all four edges, just as it did before the dialog gained the switch.
    let legacy = r#"{"op":"grow_selection","pixels":1,"grow":false}"#;
    roundtrip(&mut ed, serde_json::from_str(legacy).unwrap());
    assert_eq!(ed.document().selection_bounds(), Some((1, 1, 6, 4)));

    ed.apply(rect(0., 0., 5.5, 5., Combine::Replace)).unwrap();
    let edge = sel(&ed, 5, 0);
    assert!(edge > 0. && edge < 1.);
    roundtrip(
        &mut ed,
        Command::ShrinkSelection {
            pixels: 2,
            canvas_border: false,
        },
    );
    assert_eq!(sel(&ed, 3, 0), edge);
    assert_eq!(sel(&ed, 0, 4), 1.);
}

#[test]
fn select_from_layer_opacity_takes_alpha() {
    let (mut ed, id) = editor_with(50, 50, &[((5, 5), [0.5, 0.0, 0.0, 0.5]), ((6, 5), RED)]);
    roundtrip(
        &mut ed,
        Command::SelectFromLayerOpacity {
            layer: id,
            combine: Combine::Replace,
        },
    );
    assert_eq!(
        (sel(&ed, 5, 5), sel(&ed, 6, 5), sel(&ed, 7, 5)),
        (0.5, 1.0, 0.0)
    );
    assert_eq!(ed.document().selection_bounds(), Some((5, 5, 7, 6)));
}

// ---- painting limited by the selection ----

/// Soft selection: the left half 0.5, the right half 1, nothing below
/// y = 150 (300×200 canvas).
fn soft_selection(ed: &mut Editor) {
    let Outcome::LayerAdded { layer: tmp } = ed
        .apply(Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!()
    };
    ed.apply(rect(0.0, 0.0, 150.0, 150.0, Combine::Replace))
        .unwrap();
    ed.apply(Command::Fill {
        layer: tmp,
        color: Color([0, 0, 0]),
        opacity: 0.5,
        target: Target::Pixels,
    })
    .unwrap();
    ed.apply(rect(150.0, 0.0, 300.0, 150.0, Combine::Replace))
        .unwrap();
    ed.apply(Command::Fill {
        layer: tmp,
        color: Color([0, 0, 0]),
        opacity: 1.0,
        target: Target::Pixels,
    })
    .unwrap();
    ed.apply(Command::SelectFromLayerOpacity {
        layer: tmp,
        combine: Combine::Replace,
    })
    .unwrap();
    ed.apply(Command::DeleteLayer { layer: tmp }).unwrap();
    assert_eq!(
        (sel(ed, 10, 10), sel(ed, 200, 10), sel(ed, 10, 160)),
        (0.5, 1.0, 0.0)
    );
}

/// Something to paint over and mix with.
fn striped() -> Vec<((i32, i32), Px)> {
    (0..200)
        .flat_map(|y| (100..170).map(move |x| ((x, y), [0.1, 0.2, 0.7, 1.0])))
        .collect()
}

#[test]
fn plain_strokes_change_selected_pixels_by_the_selected_amount() {
    let path = pts(&[(10.0, 20.0), (290.0, 120.0), (20.0, 190.0)]);
    for tool in [ToolKind::Pencil, ToolKind::Airbrush, ToolKind::Eraser] {
        let brush = BrushParams {
            size: 24.0,
            color: Color([200, 30, 60]),
            ..tool.preset()
        };
        let (mut full, id) = editor_with(300, 200, &striped());
        let (mut limited, _) = editor_with(300, 200, &striped());
        soft_selection(&mut limited);
        let orig = full.document().layer(id).unwrap().clone();
        full.apply(Command::Stroke {
            symmetry: None,
            layer: id,
            brush: brush.clone(),
            points: path.clone(),
            target: Target::Pixels,
        })
        .unwrap();
        roundtrip(
            &mut limited,
            Command::Stroke {
                symmetry: None,
                layer: id,
                brush,
                points: path.clone(),
                target: Target::Pixels,
            },
        );
        let mut changed = 0;
        for y in 0..200 {
            for x in 0..300 {
                let s = limited.document().selection().get(x, y);
                let (o, f, l) = (
                    orig.pixel(x, y),
                    layer_px(&full, id, x, y),
                    layer_px(&limited, id, x, y),
                );
                for c in 0..4 {
                    let want = o[c] + (f[c] - o[c]) * s;
                    // both strokes are rounded to the stored 1/32768 grid
                    assert!(
                        (l[c] - want).abs() <= 1.0 / 32768.0,
                        "{tool:?} ({x}, {y}): {l:?} vs {want} o={o:?} f={f:?} s={s}"
                    );
                }
                changed += usize::from(l != o);
            }
        }
        assert!(changed > 1000, "{tool:?} painted something");
    }
}

/// What the live preview shows with a selection is exactly what committing
/// the stroke gives, for every tool, with a soft selection.
#[test]
fn stroke_preview_matches_commit_with_a_selection() {
    use crate::stroke::StrokeBuilder;
    let path: Vec<StrokePoint> = (0..30)
        .map(|i| StrokePoint {
            x: 10.0 + i as f32 * 9.6,
            y: 20.0 + i as f32 * 5.5,
            pressure: 1.0 - i as f32 / 40.0,
            tip_angle: None,
        })
        .collect();
    for tool in ToolKind::ALL {
        let (mut ed, id) = editor_with(300, 200, &striped());
        soft_selection(&mut ed);
        let brush = BrushParams {
            size: 30.0,
            density: 0.7,
            color: Color([200, 30, 60]),
            ..tool.preset()
        };
        let doc = ed.document().clone();
        let mut builder = StrokeBuilder::for_document(brush.clone(), &doc).unwrap();
        for &p in &path {
            builder.push(doc.layer(id).unwrap(), p).unwrap();
        }
        builder.finish(doc.layer(id).unwrap());
        let preview = builder.preview(id);
        let shown: Vec<Vec<u8>> = [(0, 0), (1, 0)]
            .iter()
            .map(|&k| doc.render_tile_rgba8(k, Some(&preview)))
            .collect();
        ed.apply(Command::Stroke {
            symmetry: None,
            layer: id,
            brush,
            points: path.clone(),
            target: Target::Pixels,
        })
        .unwrap();
        let after = ed.document();
        assert_ne!(shown[0], doc.render_tile_rgba8((0, 0), None), "{tool:?}");
        assert_eq!(shown[0], after.render_tile_rgba8((0, 0), None), "{tool:?}");
        assert_eq!(shown[1], after.render_tile_rgba8((1, 0), None), "{tool:?}");
        // nothing changed where nothing is selected
        for y in 150..200 {
            for x in 0..300 {
                assert_eq!(
                    layer_px(&ed, id, x, y),
                    doc.layer(id).unwrap().pixel(x, y),
                    "{tool:?} ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn hard_selection_limits_mixing_strokes() {
    let (mut ed, id) = editor_with(300, 200, &striped());
    ed.apply(rect(120.0, 0.0, 300.0, 200.0, Combine::Replace))
        .unwrap();
    let before = ed.document().layer(id).unwrap().clone();
    roundtrip(
        &mut ed,
        Command::Stroke {
            symmetry: None,
            layer: id,
            brush: BrushParams {
                size: 40.0,
                ..ToolKind::Watercolor.preset()
            },
            points: pts(&[(20.0, 100.0), (280.0, 100.0)]),
            target: Target::Pixels,
        },
    );
    for y in 0..200 {
        for x in 0..120 {
            assert_eq!(layer_px(&ed, id, x, y), before.pixel(x, y), "({x}, {y})");
        }
    }
    assert_ne!(layer_px(&ed, id, 200, 100), before.pixel(200, 100));
}

#[test]
fn flat_fills_share_storage_and_detach_on_edit() {
    use crate::tile::TILE;
    let (mut ed, id) = editor(533, 529);
    let fill = |opacity| Command::Fill {
        layer: id,
        color: Color([37, 155, 201]),
        opacity,
        target: Target::Pixels,
    };
    roundtrip(&mut ed, fill(0.000001));
    assert!(ed.document().layer(id).unwrap().tiles.is_empty());
    for opacity in [0.37, 1.0] {
        roundtrip(&mut ed, fill(opacity));
        let tiles = &ed.document().layer(id).unwrap().tiles;
        assert_eq!(tiles.len(), 9);
        assert!(tiles[&(0, 0)].shares_pixels(&tiles[&(1, 1)]));
        assert!(tiles[&(2, 0)].shares_pixels(&tiles[&(2, 1)]));
        let [r, g, b] = Color([37, 155, 201]).to_f32();
        let pixel = crate::tile::quantize([r * opacity, g * opacity, b * opacity, opacity]);
        for (&(tx, ty), t) in tiles {
            for (i, &p) in t.raw().iter().enumerate() {
                let inside =
                    tx as usize * TILE + i % TILE < 533 && ty as usize * TILE + i / TILE < 529;
                assert_eq!(p, if inside { pixel } else { [0; 4] });
            }
        }
    }
    let saved = state(&ed);
    ed.apply(rect(1., 1., 6., 6., Combine::Replace)).unwrap();
    roundtrip(
        &mut ed,
        Command::Clear {
            layer: id,
            target: Target::Pixels,
        },
    );
    let after = &ed.document().layer(id).unwrap().tiles;
    assert!(!after[&(0, 0)].shares_pixels(&after[&(1, 1)]));
    assert_eq!(after[&(1, 1)], saved.layers[0].1[&(1, 1)]);
    assert_eq!(after[&(0, 0)].get(2, 2), [0.; 4]);
    assert_ne!(saved.layers[0].1[&(0, 0)].get(2, 2), [0.; 4]);
}

#[test]
fn filling_an_edge_keeps_existing_off_canvas_pixels() {
    let (mut ed, id) = editor_with(259, 15, &[((261, 4), RED), ((1, 19), BLUE)]);
    roundtrip(
        &mut ed,
        Command::Fill {
            layer: id,
            color: Color([0, 255, 0]),
            opacity: 1.0,
            target: Target::Pixels,
        },
    );
    assert_eq!(layer_px(&ed, id, 261, 4), RED);
    assert_eq!(layer_px(&ed, id, 1, 19), BLUE);
    assert_eq!(layer_px(&ed, id, 258, 14), [0., 1., 0., 1.]);
}

#[test]
fn fill_and_clear_respect_hard_and_soft_selections() {
    let (mut ed, id) = editor(300, 200);
    // no selection: everything
    roundtrip(
        &mut ed,
        Command::Fill {
            layer: id,
            color: Color([0, 0, 255]),
            opacity: 1.0,
            target: Target::Pixels,
        },
    );
    assert_eq!(layer_px(&ed, id, 299, 199), BLUE);
    // hard selection: only inside
    ed.apply(rect(10.0, 10.0, 20.0, 20.0, Combine::Replace))
        .unwrap();
    roundtrip(
        &mut ed,
        Command::Fill {
            layer: id,
            color: Color([255, 0, 0]),
            opacity: 1.0,
            target: Target::Pixels,
        },
    );
    assert_eq!(
        (layer_px(&ed, id, 15, 15), layer_px(&ed, id, 25, 15)),
        (RED, BLUE)
    );
    roundtrip(
        &mut ed,
        Command::Clear {
            layer: id,
            target: Target::Pixels,
        },
    );
    assert_eq!(layer_px(&ed, id, 15, 15), [0.0; 4]);
    assert_eq!(layer_px(&ed, id, 25, 15), BLUE);
    // soft selection: half
    soft_selection(&mut ed);
    roundtrip(
        &mut ed,
        Command::Fill {
            layer: id,
            color: Color([255, 0, 0]),
            opacity: 1.0,
            target: Target::Pixels,
        },
    );
    assert_eq!(layer_px(&ed, id, 50, 50), [0.5, 0.0, 0.5, 1.0]);
    assert_eq!(layer_px(&ed, id, 200, 50), RED);
    assert_eq!(layer_px(&ed, id, 50, 180), BLUE);
    roundtrip(
        &mut ed,
        Command::Clear {
            layer: id,
            target: Target::Pixels,
        },
    );
    assert_eq!(layer_px(&ed, id, 50, 50), [0.25, 0.0, 0.25, 0.5]);
    assert_eq!(layer_px(&ed, id, 200, 50), [0.0; 4]);
    assert_eq!(layer_px(&ed, id, 50, 180), BLUE);
}

// ---- moving pixels ----

#[test]
fn move_pixels_with_and_without_a_selection() {
    let (mut ed, id) = editor_with(300, 300, &[((10, 10), RED), ((100, 100), BLUE)]);
    roundtrip(
        &mut ed,
        Command::MovePixels {
            layer: id,
            dx: 250,
            dy: 5,
        },
    );
    assert_eq!(layer_px(&ed, id, 260, 15), RED);
    assert_eq!(
        layer_px(&ed, id, 350, 105),
        BLUE,
        "kept beyond the canvas edge"
    );
    assert_eq!(layer_px(&ed, id, 10, 10), [0.0; 4]);
    ed.undo().unwrap();
    // with a selection only the selected part moves, and the selection too
    ed.apply(rect(0.0, 0.0, 50.0, 50.0, Combine::Replace))
        .unwrap();
    let after = roundtrip(
        &mut ed,
        Command::MovePixels {
            layer: id,
            dx: 20,
            dy: -5,
        },
    );
    assert_eq!(layer_px(&ed, id, 30, 5), RED);
    assert_eq!(layer_px(&ed, id, 100, 100), BLUE);
    assert_eq!(after.selection.bounds(), Some((20, -5, 70, 45)));
    // only the touched tile was changed
    let Revert::Group(parts) = &ed.undo.last().unwrap().revert else {
        panic!("tiles and selection")
    };
    let Revert::Tiles { tiles, .. } = &parts[0] else {
        panic!()
    };
    assert_eq!(tiles.len(), 1);
    assert!(
        ed.apply(Command::MovePixels {
            layer: id,
            dx: i32::MAX,
            dy: 0
        })
        .is_err()
    );
}

#[test]
fn transform_layer_by_matrix_or_simple_fields() {
    let (mut ed, id) = editor_with(200, 200, &[((50, 50), RED), ((51, 50), BLUE)]);
    // matrix: move by (10, 20)
    let mut cmd = simple_transform(id);
    if let Command::TransformLayer { matrix, .. } = &mut cmd {
        *matrix = Some([1.0, 0.0, 10.0, 0.0, 1.0, 20.0]);
    }
    roundtrip(&mut ed, cmd);
    assert_eq!(layer_px(&ed, id, 60, 70), RED);
    assert_eq!(layer_px(&ed, id, 61, 70), BLUE);
    ed.undo().unwrap();
    // simple: scale ×2 around the content's middle (51, 50.5)
    let mut cmd = simple_transform(id);
    if let Command::TransformLayer {
        scale_x, scale_y, ..
    } = &mut cmd
    {
        (*scale_x, *scale_y) = (Some(2.0), Some(2.0));
    }
    roundtrip(&mut ed, cmd);
    for (x, y, p) in [(49, 50, RED), (50, 49, RED), (51, 50, BLUE), (52, 49, BLUE)] {
        assert_eq!(layer_px(&ed, id, x, y), p, "({x}, {y})");
    }
    ed.undo().unwrap();
    // rotate 90° clockwise around (50.5, 50.5): the pixel right of the
    // center goes below it
    let mut cmd = simple_transform(id);
    if let Command::TransformLayer {
        rotate_degrees,
        center,
        ..
    } = &mut cmd
    {
        (*rotate_degrees, *center) = (Some(90.0), Some([50.5, 50.5]));
    }
    roundtrip(&mut ed, cmd);
    assert_eq!(layer_px(&ed, id, 50, 50), RED);
    assert_eq!(layer_px(&ed, id, 50, 51), BLUE);
    ed.undo().unwrap();
    // with a selection only the selected pixel moves
    ed.apply(rect(50.0, 50.0, 51.0, 51.0, Combine::Replace))
        .unwrap();
    let mut cmd = simple_transform(id);
    if let Command::TransformLayer { translate_y, .. } = &mut cmd {
        *translate_y = Some(30.0);
    }
    let after = roundtrip(&mut ed, cmd);
    assert_eq!(layer_px(&ed, id, 50, 80), RED);
    assert_eq!(layer_px(&ed, id, 51, 50), BLUE);
    assert_eq!(after.selection.bounds(), Some((50, 80, 51, 81)));
    // errors
    let mut both = simple_transform(id);
    if let Command::TransformLayer {
        matrix, scale_x, ..
    } = &mut both
    {
        (*matrix, *scale_x) = (Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]), Some(2.0));
    }
    assert!(ed.apply(both).is_err());
    let mut flat = simple_transform(id);
    if let Command::TransformLayer { matrix, .. } = &mut flat {
        *matrix = Some([1.0, 2.0, 0.0, 2.0, 4.0, 0.0]);
    }
    assert!(ed.apply(flat).is_err());
    let mut huge = simple_transform(id);
    if let Command::TransformLayer {
        scale_x, scale_y, ..
    } = &mut huge
    {
        (*scale_x, *scale_y) = (Some(20000.0), Some(20000.0));
    }
    assert!(ed.apply(huge).is_err(), "result too large");
}

#[test]
fn vector_transform_preserves_optional_width_and_pressure_through_history() {
    use serde_json::json;
    let (mut ed, _) = editor(200, 200);
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!("expected a pen layer")
    };
    let path: Command = serde_json::from_value(json!({
        "op": "pen_path", "layer": layer, "curve": "bezier", "style": {"size": 4.0},
        "nodes": [{"x": 15.0, "y": 16.0, "handle_out": [18.0, 20.0], "pressure": 0.75,
                   "pressure_points": [{"at": 0.5, "pressure": 0.25}]},
                  {"x": 35.0, "y": 40.0}]
    }))
    .unwrap();
    ed.apply(path).unwrap();
    ed.apply(rect(140.0, 140.0, 150.0, 150.0, Combine::Replace))
        .unwrap();
    let original = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    let anchor = &original.paths()[0].nodes[0];
    for keep in [true, false] {
        let mut request = json!({"op": "transform_layer", "layer": layer,
            "matrix": [2.0, 0.0, 4.0, 0.0, 2.0, -1.0]});
        if keep {
            request["keep_line_width"] = json!(true);
        }
        let command: Command = serde_json::from_value(request).unwrap();
        let decoded = serde_json::from_slice(&serde_json::to_vec(&command).unwrap()).unwrap();
        assert_eq!(command, decoded);
        roundtrip(&mut ed, decoded);
        let paths = ed
            .document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .paths();
        assert_eq!(paths[0].size, Some(if keep { 4.0 } else { 8.0 }));
        let node = &paths[0].nodes[0];
        assert_eq!([node.x, node.y], [34.0, 31.0]);
        assert_eq!(node.handle_out, Some([40.0, 39.0]));
        assert_eq!(node.pressure, anchor.pressure);
        assert_eq!(node.pressure_points, anchor.pressure_points);
        assert_eq!(ed.document().selection_bounds(), Some((140, 140, 150, 150)));
        ed.undo().unwrap();
        assert_eq!(
            ed.document().layer(layer).unwrap().linework.as_ref(),
            Some(&original)
        );
    }
}

#[test]
fn selected_vector_transform_scales_only_chosen_nodes_and_segments() {
    use serde_json::json;
    let (mut ed, _) = editor(160, 120);
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!("expected ink")
    };
    let Outcome::PathAdded { path, .. } = ed
        .apply(
            serde_json::from_value(json!({
                "op": "pen_path", "layer": layer, "style": {"size": 4.},
                "nodes": [{"x": 20., "y": 25., "pressure_points": [{"at": 0.5, "pressure": 0.5}]},
                          {"x": 40., "y": 35., "pressure_points": [{"at": 0.5, "pressure": 0.5}]},
                          {"x": 60., "y": 40.}]
            }))
            .unwrap(),
        )
        .unwrap()
    else {
        panic!("expected a path")
    };
    let before = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .clone()
        .unwrap();
    for keep in [true, false] {
        let cmd = serde_json::from_value(json!({"op": "transform_layer", "layer":layer,
            "nodes": [{"path":path,"node":0},{"path":path,"node":1}],
            "matrix": [2.,0.,0.,0.,2.,0.], "keep_line_width":keep,
        }))
        .unwrap();
        roundtrip(&mut ed, cmd);
        let lines = ed
            .document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .paths();
        let nodes = &lines[0].nodes;
        assert_eq!(
            nodes.iter().map(|n| (n.x, n.y)).collect::<Vec<_>>(),
            [(40., 50.), (80., 70.), (60., 40.)]
        );
        let size = lines[0].size.unwrap();
        let scaled = if keep { 4. } else { 8. };
        assert_eq!(size * nodes[0].pressure, scaled);
        assert_eq!(size * nodes[0].pressure_points[0].pressure, 0.5 * scaled);
        assert_eq!(size * nodes[1].pressure_points[0].pressure, 2.);
        assert_eq!(size * nodes[2].pressure, 4.);
        ed.undo().unwrap();
        assert_eq!(
            ed.document().layer(layer).unwrap().linework.as_ref(),
            Some(&before)
        );
    }
    let invalid = serde_json::from_value(json!({"op": "transform_layer", "layer":layer,
        "nodes": [{"path":path,"node":0},{"path":path,"node":7}], "translate_x":10.
    }))
    .unwrap();
    assert!(ed.apply(invalid).is_err());
    assert_eq!(
        ed.document().layer(layer).unwrap().linework.as_ref(),
        Some(&before)
    );
}

#[test]
fn moving_a_mirrored_line_moves_its_symmetry_center_and_both_copies() {
    use crate::linework::{PenNode, PenStyle, Style};
    let (mut ed, _) = editor(120, 100);
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddPenLayer {
            above: None,
            parent: None,
            name: None,
        })
        .unwrap()
    else {
        panic!("expected an ink layer")
    };
    ed.apply(Command::PenPath {
        layer,
        nodes: vec![PenNode::at(35., 25.), PenNode::at(35., 55.)],
        style: PenStyle {
            size: 4.,
            ..Default::default()
        },
        closed: false,
        curve: Default::default(),
        symmetry: Some(crate::symmetry::Symmetry::Line {
            center: [40., 40.],
            angle: std::f32::consts::FRAC_PI_2,
        }),
    })
    .unwrap();
    let old = ed.document().layer(layer).unwrap().linework.clone();
    roundtrip(
        &mut ed,
        Command::MovePixels {
            layer,
            dx: 20,
            dy: 5,
        },
    );
    let moved = ed.document().layer(layer).unwrap();
    let Style::Ink(style) = &moved.linework.as_ref().unwrap().shapes[0].style else {
        unreachable!()
    };
    assert_eq!(style.symmetry.as_ref().unwrap().center, [60., 45.]);
    assert!(moved.pixel(55, 40)[3] > 0.9 && moved.pixel(65, 40)[3] > 0.9);
    assert_eq!(moved.pixel(35, 40)[3], 0.);
    ed.undo().unwrap();
    assert_eq!(ed.document().layer(layer).unwrap().linework, old);
}

#[test]
fn shape_move_keeps_off_canvas_objects_in_the_transform_frame() {
    let (mut ed, _) = editor(100, 100);
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddShapeLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!("expected a shape layer")
    };
    ed.apply(Command::AddFigure {
        layer,
        kind: Default::default(),
        rect: [20.0, 30.0, 40.0, 50.0],
        color: Color::BLACK,
        symmetry: None,
    })
    .unwrap();
    roundtrip(
        &mut ed,
        Command::MovePixels {
            layer,
            dx: -100,
            dy: 0,
        },
    );
    let shape = ed.document().layer(layer).unwrap();
    assert!(shape.tiles.is_empty());
    assert_eq!(
        shape.linework.as_ref().unwrap().paths()[0].bounds,
        Some([-80., 30., -60., 50.])
    );
    // With no explicit center, the frame follows the vector geometry off the canvas.
    let mut cmd = simple_transform(layer);
    if let Command::TransformLayer {
        scale_x,
        translate_x,
        ..
    } = &mut cmd
    {
        *scale_x = Some(2.0);
        *translate_x = Some(100.0);
    }
    roundtrip(&mut ed, cmd);
    let shape = ed.document().layer(layer).unwrap();
    assert_eq!(
        shape.linework.as_ref().unwrap().paths()[0].bounds,
        Some([10., 30., 50., 50.])
    );
    assert_eq!(shape.pixel(12, 40)[3], 1.0);
}

#[test]
fn warp_layer_maps_the_rectangle_onto_the_corners() {
    let paint: Vec<_> = (0..10)
        .flat_map(|y| (0..10).map(move |x| ((20 + x, 20 + y), RED)))
        .collect();
    let (mut ed, id) = editor_with(200, 200, &paint);
    // the content box (20, 20)–(30, 30) moved by (+50, +10)
    let corners = [[70.0, 30.0], [80.0, 30.0], [80.0, 40.0], [70.0, 40.0]];
    roundtrip(
        &mut ed,
        Command::WarpLayer {
            layer: id,
            corners,
            perspective: 0.0,
            source_rect: None,
            mode: Mode::Nearest,
        },
    );
    assert_eq!(layer_px(&ed, id, 75, 35), RED);
    assert_eq!(layer_px(&ed, id, 25, 25), [0.0; 4]);
    ed.undo().unwrap();
    // perspective: a trapezoid narrower at the top
    roundtrip(
        &mut ed,
        Command::WarpLayer {
            layer: id,
            corners: [[24.0, 20.0], [26.0, 20.0], [40.0, 40.0], [10.0, 40.0]],
            perspective: 1.0,
            source_rect: Some([20.0, 20.0, 30.0, 30.0]),
            mode: Mode::Bilinear,
        },
    );
    // full inside, nothing beside the narrow top or the wide bottom
    assert!(layer_px(&ed, id, 25, 25)[3] > 0.99);
    assert!(layer_px(&ed, id, 20, 38)[3] > 0.5);
    assert_eq!(layer_px(&ed, id, 9, 38)[3], 0.0);
    assert_eq!(layer_px(&ed, id, 21, 21)[3], 0.0);
    let flat = Command::WarpLayer {
        layer: id,
        corners: [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [30.0, 0.0]],
        perspective: 0.0,
        source_rect: None,
        mode: Mode::Nearest,
    };
    assert!(ed.apply(flat).is_err());
}

#[test]
fn grid_warp_layer_moves_with_the_nodes() {
    let paint: Vec<_> = (0..40)
        .flat_map(|y| (0..40).map(move |x| ((40 + x, 40 + y), RED)))
        .collect();
    let (mut ed, id) = editor_with(200, 200, &paint);
    let mut grid = GridWarp::new([40.0, 40.0, 80.0, 80.0], 2, 2, GridKind::Mesh);
    // every node 30 px right: the whole picture moves
    for p in grid.points.iter_mut() {
        p[0] += 30.0;
    }
    roundtrip(
        &mut ed,
        Command::GridWarpLayer {
            layer: id,
            grid: grid.clone(),
            mode: Mode::Bilinear,
        },
    );
    assert!(layer_px(&ed, id, 100, 60)[3] > 0.99);
    assert_eq!(layer_px(&ed, id, 45, 60)[3], 0.0);
    grid.points.pop();
    assert!(
        ed.apply(Command::GridWarpLayer {
            layer: id,
            grid,
            mode: Mode::Bilinear
        })
        .is_err()
    );
}

#[test]
fn flip_and_rotate_layer_like_sai() {
    let (mut ed, id) = editor_with(100, 50, &[((10, 5), RED), ((12, 5), BLUE)]);
    // whole layer, within the canvas
    roundtrip(
        &mut ed,
        Command::FlipLayer {
            layer: id,
            horizontal: true,
        },
    );
    assert_eq!(layer_px(&ed, id, 89, 5), RED);
    assert_eq!(layer_px(&ed, id, 87, 5), BLUE);
    ed.undo().unwrap();
    roundtrip(
        &mut ed,
        Command::FlipLayer {
            layer: id,
            horizontal: false,
        },
    );
    assert_eq!(layer_px(&ed, id, 10, 44), RED);
    ed.undo().unwrap();
    // around the middle of the painted area (10..13 → middle 11, 5)
    roundtrip(
        &mut ed,
        Command::RotateLayer90 {
            layer: id,
            clockwise: true,
        },
    );
    assert_eq!(layer_px(&ed, id, 10, 4), RED);
    assert_eq!(layer_px(&ed, id, 10, 6), BLUE);
    ed.undo().unwrap();
    // with a selection: only the selected part, within its bounds
    ed.apply(rect(10.0, 0.0, 12.0, 10.0, Combine::Replace))
        .unwrap();
    let after = roundtrip(
        &mut ed,
        Command::FlipLayer {
            layer: id,
            horizontal: true,
        },
    );
    assert_eq!(layer_px(&ed, id, 11, 5), RED);
    assert_eq!(layer_px(&ed, id, 12, 5), BLUE);
    assert_eq!(after.selection.bounds(), Some((10, 0, 12, 10)));
    roundtrip(
        &mut ed,
        Command::RotateLayer90 {
            layer: id,
            clockwise: false,
        },
    );
    assert_eq!(ed.document().selection_bounds(), Some((6, 4, 16, 6)));
}

// ---- the whole canvas ----

/// Two layers with paint, and a selection.
fn canvas_editor() -> (Editor, LayerId, LayerId) {
    let (mut ed, a) = editor_with(300, 200, &[((1, 2), RED), ((299, 199), BLUE)]);
    let Outcome::LayerAdded { layer: b } = ed
        .apply(Command::AddLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!()
    };
    ed.apply(rect(0.0, 0.0, 10.0, 10.0, Combine::Replace))
        .unwrap();
    ed.apply(Command::Fill {
        layer: b,
        color: Color([255, 0, 0]),
        opacity: 1.0,
        target: Target::Pixels,
    })
    .unwrap();
    (ed, a, b)
}

#[test]
fn flip_and_rotate_canvas() {
    let (mut ed, a, b) = canvas_editor();
    let after = roundtrip(&mut ed, Command::FlipCanvas { horizontal: true });
    assert_eq!(layer_px(&ed, a, 298, 2), RED);
    assert_eq!(layer_px(&ed, a, 0, 199), BLUE);
    assert_eq!(layer_px(&ed, b, 295, 5), RED);
    assert!(after.selection.tiles.is_empty(), "the selection is removed");
    ed.undo().unwrap();
    let after = roundtrip(&mut ed, Command::RotateCanvas90 { clockwise: true });
    assert_eq!(after.size, (200, 300));
    assert_eq!(layer_px(&ed, a, 197, 1), RED);
    assert_eq!(layer_px(&ed, a, 0, 299), BLUE);
    assert_eq!(layer_px(&ed, b, 195, 5), RED);
    ed.apply(Command::RotateCanvas90 { clockwise: false })
        .unwrap();
    assert_eq!(state(&ed).size, (300, 200));
    assert_eq!(layer_px(&ed, a, 1, 2), RED);
    assert_eq!(ed.take_dirty(), Dirty::All);
    assert!(ed.take_selection_dirty());
}

#[test]
fn resize_canvas_keeps_the_anchor_in_place() {
    let (mut ed, a, b) = canvas_editor();
    let after = roundtrip(
        &mut ed,
        Command::ResizeCanvas {
            width: 400,
            height: 100,
            anchor: Anchor::Center,
        },
    );
    assert_eq!(after.size, (400, 100));
    // +50 px left, −50 px top: (1, 2) goes off the canvas and is cut
    assert_eq!(layer_px(&ed, a, 51, -48), [0.0; 4]);
    assert_eq!(layer_px(&ed, b, 55, 0), [0.0; 4]);
    ed.undo().unwrap();
    roundtrip(
        &mut ed,
        Command::ResizeCanvas {
            width: 310,
            height: 205,
            anchor: Anchor::BottomRight,
        },
    );
    assert_eq!(layer_px(&ed, a, 11, 7), RED);
    assert_eq!(layer_px(&ed, a, 309, 204), BLUE);
    for (w, h) in [(0, 10), (10, MAX_SIDE_TEST + 1)] {
        assert!(
            ed.apply(Command::ResizeCanvas {
                width: w,
                height: h,
                anchor: Anchor::TopLeft
            })
            .is_err()
        );
    }
}

const MAX_SIDE_TEST: u32 = crate::document::MAX_SIDE;

#[test]
fn maximum_square_resize_and_selections_budget_the_operation() {
    let (mut ed, id) = editor_with(2, 2, &[((1, 1), RED)]);
    roundtrip(
        &mut ed,
        Command::ResizeCanvas {
            width: MAX_SIDE_TEST,
            height: MAX_SIDE_TEST,
            anchor: Anchor::BottomRight,
        },
    );
    assert_eq!(ed.document().layers[0].tiles.len(), 1);
    assert_eq!(layer_px(&ed, id, 99_999, 99_999), RED);
    let state = ed.state_id();
    for cmd in [Command::SelectAll, Command::InvertSelection] {
        assert!(matches!(
            ed.apply(cmd).unwrap_err(),
            crate::Error::Notice(crate::Notice::OutOfMemory(_))
        ));
        assert_eq!(ed.state_id(), state);
        assert!(ed.document().selection().tiles.is_empty());
    }
    roundtrip(
        &mut ed,
        rect(99_998., 99_998., 100_000., 100_000., Combine::Replace),
    );
    assert_eq!(ed.document().selection().tiles.len(), 1);
}

#[test]
fn large_square_wand_and_fills_use_their_sparse_targets() {
    let (mut ed, id) = editor_with(100_000, 100_000, &[((99_993, 99_994), RED)]);
    let wand = |x, y| Command::SelectWand {
        x,
        y,
        source: SampleSource::Layer(id),
        tolerance: 0,
        mode: Default::default(),
        gap: 0,
        expand: 0,
        omissions: false,
        antialias: false,
        ignore_selected: false,
        combine: Combine::Replace,
    };
    assert!(ed.apply(wand(0., 0.)).is_err());
    ed.apply(wand(99_993., 99_994.)).unwrap();
    assert_eq!(ed.document().selection().tiles.len(), 1);
    ed.apply(Command::Deselect).unwrap();
    ed.doc.layers[0].props.locks.alpha = true;
    roundtrip(
        &mut ed,
        Command::Fill {
            layer: id,
            target: Target::Pixels,
            color: Color::BLACK,
            opacity: 1.,
        },
    );
    assert_eq!(layer_px(&ed, id, 99_993, 99_994), [0., 0., 0., 1.]);
    assert_eq!(ed.document().layers[0].tiles.len(), 1);
    let mut mask = LayerMask::new();
    mask.hide_mut().set(99_993, 99_994, 1.);
    ed.doc.layers[0].mask = Some(mask);
    roundtrip(
        &mut ed,
        Command::Fill {
            layer: id,
            target: Target::Mask,
            color: Color::WHITE,
            opacity: 1.,
        },
    );
    assert!(
        ed.document().layers[0]
            .mask
            .as_ref()
            .unwrap()
            .hide
            .tiles
            .is_empty()
    );
}

#[test]
fn oversized_axes_report_sai_messages_before_changing_state() {
    let (mut ed, _, _) = canvas_editor();
    let before = (ed.document().width, ed.document().height, ed.state_id());
    for (w, h, msg) in [
        (100001, 1, "wider than the 100000-pixel limit"),
        (1, 100001, "taller than the 100000-pixel limit"),
    ] {
        assert!(
            Document::new(w, h, None)
                .unwrap_err()
                .to_string()
                .contains(msg)
        );
        let err = ed
            .apply(Command::ResizeCanvas {
                width: w,
                height: h,
                anchor: Anchor::TopLeft,
            })
            .unwrap_err();
        assert!(err.to_string().contains(msg));
        assert_eq!(
            (ed.document().width, ed.document().height, ed.state_id()),
            before
        );
    }
}

#[test]
fn resample_canvas_scales_every_layer() {
    let (mut ed, a, b) = canvas_editor();
    let after = roundtrip(
        &mut ed,
        Command::ResampleCanvas {
            width: 600,
            height: 400,
            mode: Mode::Nearest,
        },
    );
    assert_eq!(after.size, (600, 400));
    for (x, y) in [(2, 4), (3, 5)] {
        assert_eq!(layer_px(&ed, a, x, y), RED);
    }
    assert_eq!(layer_px(&ed, a, 599, 399), BLUE);
    assert_eq!(layer_px(&ed, b, 19, 19), RED);
    assert_eq!(layer_px(&ed, b, 20, 19), [0.0; 4]);
    ed.undo().unwrap();
    roundtrip(
        &mut ed,
        Command::ResampleCanvas {
            width: 30,
            height: 20,
            mode: Mode::Bicubic,
        },
    );
    let p = layer_px(&ed, b, 0, 0);
    assert!(p[3] > 0.2 && (p[0] - p[3]).abs() < 1e-3, "{p:?}");
    assert_eq!(layer_px(&ed, b, 10, 10), [0.0; 4]);
    assert!(
        ed.apply(Command::ResampleCanvas {
            width: MAX_SIDE_TEST + 1,
            height: 5,
            mode: Mode::Bicubic
        })
        .is_err()
    );
}

// ---- bookkeeping ----

#[test]
fn dirty_reports_pixels_and_selection_separately() {
    let (mut ed, id) = editor_with(600, 300, &[((10, 10), RED)]);
    ed.take_dirty();
    assert!(
        ed.take_selection_dirty(),
        "a new editor draws the selection"
    );
    ed.apply(rect(0.0, 0.0, 20.0, 20.0, Combine::Replace))
        .unwrap();
    assert_eq!(ed.take_dirty(), Dirty::Nothing);
    assert!(ed.take_selection_dirty());
    assert!(!ed.take_selection_dirty());
    ed.apply(Command::MovePixels {
        layer: id,
        dx: 300,
        dy: 0,
    })
    .unwrap();
    assert_eq!(
        ed.take_dirty(),
        Dirty::Tiles([(0, 0), (1, 0)].into_iter().collect())
    );
    assert!(ed.take_selection_dirty());
    ed.undo().unwrap();
    assert!(ed.take_selection_dirty());
    assert_ne!(ed.take_dirty(), Dirty::Nothing);
}

#[test]
fn new_commands_parse_from_json() {
    let cases = [
        r#"{"op":"select_rect","x0":1,"y0":2,"x1":30,"y1":40}"#,
        r#"{"op":"select_rect","x0":1,"y0":2,"x1":30,"y1":40,"combine":"add"}"#,
        r#"{"op":"select_polygon","points":[[0,0],[10,0],[5,8]],"combine":"subtract","antialias":false}"#,
        r#"{"op":"select_wand","x":5,"y":6,"source":{"layer":2},"tolerance":12}"#,
        r#"{"op":"select_wand","x":5,"y":6,"source":"flattened","gap":3,"expand":2,"omissions":true,"combine":"intersect"}"#,
        r#"{"op":"select_all"}"#,
        r#"{"op":"deselect"}"#,
        r#"{"op":"invert_selection"}"#,
        r#"{"op":"grow_selection","pixels":3}"#,
        r#"{"op":"grow_selection","pixels":3,"grow":false}"#,
        r#"{"op":"select_from_layer_opacity","layer":2}"#,
        r#"{"op":"move_pixels","layer":2,"dx":-5,"dy":7}"#,
        r#"{"op":"transform_layer","layer":2,"matrix":[1,0,5,0,1,6],"mode":"nearest"}"#,
        r#"{"op":"transform_layer","layer":2,"scale_x":2,"rotate_degrees":45,"center":[10,10]}"#,
        r#"{"op":"warp_layer","layer":2,"corners":[[0,0],[10,0],[12,9],[1,10]],"perspective":1}"#,
        r#"{"op":"grid_warp_layer","layer":2,"grid":{"src":[0,0,10,10],"cols":1,"rows":1,"points":[[0,0],[10,0],[0,10],[10,12]],"kind":"mesh","blend":false}}"#,
        r#"{"op":"flip_layer","layer":2,"horizontal":true}"#,
        r#"{"op":"rotate_layer_90","layer":2,"clockwise":false}"#,
        r#"{"op":"flip_canvas","horizontal":false}"#,
        r#"{"op":"rotate_canvas_90","clockwise":true}"#,
        r#"{"op":"resize_canvas","width":10,"height":20,"anchor":"bottom_right"}"#,
        r#"{"op":"resize_canvas","width":10,"height":20}"#,
        r#"{"op":"resample_canvas","width":10,"height":20,"mode":"lanczos3"}"#,
    ];
    let (mut ed, _) = editor_with(64, 64, &[((5, 6), RED)]);
    for json in cases {
        let cmd: Command = serde_json::from_str(json).unwrap_or_else(|e| panic!("{json}: {e}"));
        let back: Command = serde_json::from_str(&serde_json::to_string(&cmd).unwrap()).unwrap();
        assert_eq!(cmd, back, "{json}");
        if !matches!(cmd, Command::GrowSelection { .. })
            || ed.document().selection_bounds().is_some()
        {
            ed.apply(cmd).unwrap_or_else(|e| panic!("{json}: {e}"));
        }
    }
    // defaults
    let cmd: Command =
        serde_json::from_str(r#"{"op":"select_polygon","points":[[0,0],[1,0],[0,1]]}"#).unwrap();
    assert_eq!(
        cmd,
        Command::SelectPolygon {
            points: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            combine: Combine::Replace,
            antialias: true
        }
    );
    for bad in [
        r#"{"op":"select_rect","x0":1,"y0":2,"x1":3}"#,
        r#"{"op":"select_wand","x":1,"y":2,"source":"layer"}"#,
        r#"{"op":"rotate_layer90","layer":1,"clockwise":true}"#,
        r#"{"op":"resize_canvas","width":1,"height":1,"anchor":"middle"}"#,
    ] {
        assert!(serde_json::from_str::<Command>(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_selection_survives_layer_commands_and_is_independent_of_layers() {
    let (mut ed, id) = editor(64, 64);
    ed.apply(rect(0.0, 0.0, 8.0, 8.0, Combine::Replace))
        .unwrap();
    ed.apply(Command::AddLayer {
        name: None,
        above: None,
        parent: None,
    })
    .unwrap();
    ed.apply(Command::DeleteLayer { layer: id }).unwrap();
    assert_eq!(ed.document().selection_bounds(), Some((0, 0, 8, 8)));
    ed.undo().unwrap();
    ed.undo().unwrap();
    ed.undo().unwrap();
    assert!(ed.document().selection().tiles.is_empty());
    let _ = pixel(&HashMap::new(), 0, 0);
}
