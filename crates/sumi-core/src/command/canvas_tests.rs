//! Canvas and content-bound placement transforms, including exact spilled history.
use super::*;
use crate::{canvas_ops, persgrid::PerspectiveGrid, text::TextLayer};
use serde_json::json;

fn command(value: serde_json::Value) -> Command {
    serde_json::from_value(value).unwrap()
}

fn added(ed: &mut Editor, value: serde_json::Value) -> LayerId {
    let Outcome::LayerAdded { layer } = ed.apply(command(value)).unwrap() else {
        panic!()
    };
    layer
}

#[test]
fn effect_color_is_reversible() {
    use crate::EffectColor::*;
    let mut ed = Editor::new(Document::new(2, 2, None).unwrap());
    for color in [Vivid, Deep, Multiply, Ver1, Normal] {
        let before = ed.doc.effect_color;
        ed.apply(Command::SetEffectColor { color }).unwrap();
        assert_eq!(ed.doc.effect_color, color);
        ed.undo().unwrap();
        assert_eq!(ed.doc.effect_color, before);
        ed.redo().unwrap();
        assert_eq!(ed.doc.effect_color, color);
    }
}

#[test]
fn layer_count_boundary_is_atomic() {
    let mut doc = Document::new(1, 1, None).unwrap();
    for _ in 1..8189 {
        let id = doc.layers.last().unwrap().id + 1;
        doc.layers.push(crate::Layer::new(id, ""));
    }
    let mut ed = Editor::new(doc);
    let id = added(&mut ed, json!({"op":"add_folder"}));
    let next = ed.doc.next_id();
    assert!(
        ed.apply(Command::DuplicateLayer { layer: id })
            .unwrap_err()
            .to_string()
            .contains("8190")
    );
    assert_eq!(ed.doc.next_id(), next);
    ed.undo().unwrap();
    assert_eq!(ed.doc.walk().len(), 8189);
}

fn fixture(text: bool, grid: bool, mixed: bool) -> Document {
    let mut ed = Editor::new(Document::new(160, 120, None).unwrap());
    if text {
        let id = added(
            &mut ed,
            json!({"op":"add_text_layer", "x":23.25, "y":31.75, "text":"Sumi", "size":18.125}),
        );
        let l = ed.doc.layer_mut(id).unwrap();
        let t = Arc::make_mut(l.text.as_mut().unwrap());
        // Keep a stale original header: placement transforms must not rewrite extra.
        t.extra = crate::text::to_bytes(t);
        t.matrix = [1.0, 0.125, -0.25, 0.875];
        t.runs[0].size = 18.12345;
        l.tiles = crate::text::render(t, (160, 120));
    }
    if grid {
        for points in [2, 3] {
            let id = added(&mut ed, json!({"op":"add_grid_layer", "points":points}));
            let g = Arc::make_mut(ed.doc.layer_mut(id).unwrap().grid.as_mut().unwrap());
            g.angle = 0.37;
            g.offset = [7.123456789012345, -0.0];
            g.anchor = [11.25, 37.5];
            g.red_finite = points == 2;
            if points == 3 {
                g.red = [3., 4.];
                g.depth_distance = -13.7;
            }
            g.extra = b"test\x03\0\0\0xyz".to_vec();
        }
    }
    if mixed {
        ed.doc.layers[0]
            .tiles
            .entry((0, 0))
            .or_insert_with(Tile::transparent)
            .set(17, 19, [0.2, 0.1, 0.3, 0.5]);
        let pen = added(&mut ed, json!({"op":"add_pen_layer"}));
        ed.apply(command(json!({"op":"pen_path", "layer":pen,
            "nodes":[{"x":14,"y":17,"sharp":true},{"x":45,"y":29,"sharp":true}]})))
            .unwrap();
        let ids = ed.doc.layers.iter().map(|l| l.id).collect();
        let Outcome::LayerAdded { layer } = ed
            .apply(Command::GroupLayers {
                layers: ids,
                name: None,
            })
            .unwrap()
        else {
            panic!()
        };
        ed.apply(Command::AddMask {
            layer,
            init: MaskInit::RevealAll,
        })
        .unwrap();
        ed.doc.layer_mut(layer).unwrap().mask.as_mut().unwrap().hide =
            Arc::new(crate::selection::rect(8., 10., 12., 20.));
    }
    ed.doc.selection = Arc::new(crate::selection::rect(3., 4., 12., 16.));
    ed.doc
}

fn cases() -> Vec<(Command, [f64; 6])> {
    vec![
        (
            Command::FlipCanvas { horizontal: true },
            [-1., 0., 160., 0., 1., 0.],
        ),
        (
            Command::FlipCanvas { horizontal: false },
            [1., 0., 0., 0., -1., 120.],
        ),
        (
            Command::RotateCanvas90 { clockwise: true },
            [0., -1., 120., 1., 0., 0.],
        ),
        (
            Command::RotateCanvas90 { clockwise: false },
            [0., 1., 0., -1., 0., 160.],
        ),
        (
            Command::ResizeCanvas {
                width: 183,
                height: 137,
                anchor: Anchor::BottomRight,
            },
            [1., 0., 23., 0., 1., 17.],
        ),
        (
            Command::ResampleCanvas {
                width: 240,
                height: 90,
                mode: Mode::Nearest,
            },
            [1.5, 0., 0., 0., 0.75, 0.],
        ),
    ]
}

fn assert_document(a: &Document, b: &Document) {
    assert_eq!(
        (
            a.width,
            a.height,
            a.background,
            a.next_id(),
            a.resolution,
            a.effect_color
        ),
        (
            b.width,
            b.height,
            b.background,
            b.next_id(),
            b.resolution,
            b.effect_color
        )
    );
    assert_eq!(a.selection, b.selection);
    assert_eq!(a.file_extra, b.file_extra);
    fn layers(a: &[Layer], b: &[Layer]) {
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(b) {
            assert_eq!(a.id, b.id);
            assert_eq!(a.props, b.props);
            assert_eq!(a.tiles, b.tiles);
            assert_eq!(a.mask, b.mask);
            assert_eq!(a.foreign, b.foreign);
            assert_eq!(a.linework, b.linework);
            assert_eq!(a.file_extra, b.file_extra);
            assert_eq!(a.children.is_some(), b.children.is_some());
            layers(a.children(), b.children());
            // Binary comparison also distinguishes signed zero and preserves stale extra.
            for (a, b) in [
                (
                    Revert::Text {
                        layer: a.id,
                        text: a.text.clone(),
                    },
                    Revert::Text {
                        layer: b.id,
                        text: b.text.clone(),
                    },
                ),
                (
                    Revert::Grid {
                        layer: a.id,
                        grid: a.grid.clone(),
                    },
                    Revert::Grid {
                        layer: b.id,
                        grid: b.grid.clone(),
                    },
                ),
            ] {
                assert_eq!(spill::encode(&a).unwrap(), spill::encode(&b).unwrap());
            }
        }
    }
    layers(&a.layers, &b.layers);
}

fn assert_text_formula(old: &TextLayer, new: &TextLayer, m: [f64; 6]) {
    let [x, y] = old.origin;
    let [a, b, c, d] = old.matrix;
    assert_eq!(
        new.origin,
        [m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]]
    );
    assert_eq!(
        new.matrix,
        [
            m[0] * a + m[1] * b,
            m[3] * a + m[4] * b,
            m[0] * c + m[1] * d,
            m[3] * c + m[4] * d
        ]
    );
    assert_eq!(new.runs, old.runs);
    assert_eq!(new.vertical, old.vertical);
    assert_eq!(new.extra, old.extra);
}

fn assert_text_resample_formula(old: &TextLayer, new: &TextLayer, sx: f64, sy: f64) {
    let [a, b, c, d] = old.matrix;
    let length = (c * sx).hypot(d * sy);
    assert_eq!(new.origin, [old.origin[0] * sx, old.origin[1] * sy]);
    assert_eq!(
        new.matrix,
        [
            a * sx / length,
            b * sy / length,
            c * sx / length,
            d * sy / length
        ]
    );
    let mut runs = old.runs.clone();
    for r in &mut runs {
        r.size = ((f64::from(r.size) * (length / c.hypot(d)) * 100.).round() / 100.) as f32;
    }
    assert_eq!(new.runs, runs);
    assert_eq!(new.vertical, old.vertical);
    assert_eq!(new.extra, old.extra);
}

#[test]
fn canvas_operations_transform_hidden_ruler_and_undo_exactly() {
    for (cmd, m) in cases() {
        let mut doc = Document::new(160, 120, None).unwrap();
        let mut l = Layer::new(77, "ruler");
        let mut r = crate::persruler::PerspectiveRuler::new(3, [65.5, 37.5], 25.);
        r.angle = 0.31;
        l.attach_perspective_ruler(Arc::new(r.clone()));
        l.props.visible = false;
        doc.layers.push(l);
        let mut ed = Editor::new(doc);
        ed.apply(cmd).unwrap();
        assert_eq!(
            ed.document().layers[1].pers.as_deref(),
            r.transformed(m).as_ref()
        );
        ed.undo().unwrap();
        assert_eq!(ed.document().layers[1].pers.as_deref(), Some(&r));
        ed.apply(Command::RotateLayer90 {
            layer: 77,
            clockwise: true,
        })
        .unwrap();
        let after = ed.document().layers[1].pers.as_ref().unwrap();
        assert_eq!(after.offset, r.offset);
        assert!((after.angle - r.angle - std::f64::consts::FRAC_PI_2).abs() < 1e-8);
    }
}

#[test]
fn canvas_text_grid_and_mixed_layers_follow_placement_rules_and_undo() {
    for (text, grid, mixed) in [
        (true, false, false),
        (false, true, false),
        (true, true, true),
    ] {
        for (cmd, m) in cases() {
            let before = fixture(text, grid, mixed);
            assert!(!before.has_foreign());
            let mut ed = Editor::new(before.clone());
            let resample = matches!(cmd, Command::ResampleCanvas { .. });
            ed.apply(cmd).unwrap();
            assert!(ed.doc.selection.tiles.is_empty());
            for l in before.walk() {
                let new = ed.doc.layer(l.id).unwrap();
                if let Some(t) = &l.text {
                    if resample {
                        assert_text_resample_formula(t, new.text.as_ref().unwrap(), m[0], m[4]);
                    } else {
                        assert_text_formula(t, new.text.as_ref().unwrap(), m);
                    }
                }
                if let Some(g) = &l.grid {
                    assert_eq!(new.grid.as_deref(), g.transformed(m).as_ref());
                }
            }
            let after = ed.doc.clone();
            ed.undo().unwrap();
            assert_document(&ed.doc, &before);
            ed.redo().unwrap();
            assert_document(&ed.doc, &after);
        }
    }
}

#[test]
fn canvas_resample_folds_scale_into_text_size_and_undo_is_bit_exact() {
    let mut ed = Editor::new(Document::new(200, 100, None).unwrap());
    let id = added(
        &mut ed,
        json!({"op":"add_text_layer", "x":23.25, "y":31.75, "text":"中A", "size":24}),
    );
    let l = ed.doc.layer_mut(id).unwrap();
    let text = Arc::make_mut(l.text.as_mut().unwrap());
    text.extra = crate::text::to_bytes(text);
    let before = ed.doc.clone();
    ed.apply(Command::ResampleCanvas {
        width: 400,
        height: 300,
        mode: Mode::Nearest,
    })
    .unwrap();
    let l = ed.doc.layer(id).unwrap();
    let text = l.text.as_ref().unwrap();
    assert_eq!(text.origin, [46.5, 95.25]);
    assert_eq!(text.matrix, [2. / 3., 0., 0., 1.]);
    assert_eq!(text.runs[0].size, 72.);
    assert_eq!(l.tiles, crate::text::render(text, (400, 300)));
    let after = ed.doc.clone();
    ed.undo().unwrap();
    assert_document(&ed.doc, &before);
    ed.redo().unwrap();
    assert_document(&ed.doc, &after);
}

#[test]
fn canvas_resample_invalid_text_size_is_atomic() {
    for size in [0.01, 1000.] {
        let mut doc = fixture(true, true, true);
        let l = doc
            .walk()
            .into_iter()
            .find(|l| l.text.is_some())
            .unwrap()
            .id;
        Arc::make_mut(doc.layer_mut(l).unwrap().text.as_mut().unwrap()).runs[0].size = size;
        let before = doc.clone();
        let mut ed = Editor::new(doc);
        let state = ed.state_id();
        let (width, height) = if size < 1. { (80, 60) } else { (320, 240) };
        let error = ed
            .apply(Command::ResampleCanvas {
                width,
                height,
                mode: Mode::Nearest,
            })
            .unwrap_err()
            .to_string();
        assert!(error.contains("resampled text"));
        assert_eq!(ed.state_id(), state);
        assert!(!ed.can_undo());
        assert_document(&ed.doc, &before);
    }
}

fn alpha_bounds(image: &[u8], width: u32) -> [i32; 4] {
    let mut b = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
    for (i, p) in image
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(_, p)| p[3] > 0)
    {
        let (x, y) = (i as i32 % width as i32, i as i32 / width as i32);
        b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
        assert!(p[3] > 0);
    }
    assert!(b[0] < b[2]);
    b
}

#[test]
fn text_composite_matches_pixel_flip_rotate_and_anchor_translation() {
    for vertical in [false, true] {
        for (cmd, _) in cases().into_iter().take(5) {
            let mut before = fixture(true, false, false);
            let l = before.layers.iter_mut().find(|l| l.text.is_some()).unwrap();
            let t = Arc::make_mut(l.text.as_mut().unwrap());
            t.vertical = vertical;
            // The renderer maps glyph pixel centres forward and floors them.
            // With the fixture's dyadic origin an eighth of the centres land
            // exactly on a pixel boundary, where flooring a mirrored coordinate
            // picks the other neighbour; keep the centres off the boundaries.
            t.origin = [23.3, 31.7];
            l.tiles = crate::text::render(t, (160, 120));
            let p = before.render_rgba8();
            let original_bounds = alpha_bounds(&p, 160);
            let mut expected = vec![
                0;
                match cmd {
                    Command::ResizeCanvas { .. } => 183 * 137 * 4,
                    _ => p.len(),
                }
            ];
            let mut ed = Editor::new(before);
            ed.apply(cmd.clone()).unwrap();
            for y in 0..120 {
                for x in 0..160 {
                    let (nx, ny) = match cmd {
                        Command::FlipCanvas { horizontal } => {
                            canvas_ops::flip_map(160, 120, horizontal)(x, y)
                        }
                        Command::RotateCanvas90 { clockwise } => {
                            canvas_ops::rotate_map(160, 120, clockwise)(x, y)
                        }
                        Command::ResizeCanvas { .. } => (x + 23, y + 17),
                        _ => unreachable!(),
                    };
                    let src = ((y * 160 + x) * 4) as usize;
                    let dst = ((ny as u32 * ed.doc.width + nx as u32) * 4) as usize;
                    expected[dst..dst + 4].copy_from_slice(&p[src..src + 4]);
                }
            }
            let q = ed.doc.render_rgba8();
            let bounds = alpha_bounds(&q, ed.doc.width);
            for (a, b) in bounds
                .into_iter()
                .zip(alpha_bounds(&expected, ed.doc.width))
            {
                assert!(a.abs_diff(b) <= 1);
            }
            if matches!(cmd, Command::ResizeCanvas { .. }) {
                assert_eq!(
                    bounds,
                    [
                        original_bounds[0] + 23,
                        original_bounds[1] + 17,
                        original_bounds[2] + 23,
                        original_bounds[3] + 17
                    ]
                );
            }
            let alpha: u64 = p.as_chunks::<4>().0.iter().map(|p| u64::from(p[3])).sum();
            let difference: u64 = q
                .as_chunks::<4>()
                .0
                .iter()
                .zip(expected.as_chunks::<4>().0)
                .map(|(a, b)| u64::from(a[3].abs_diff(b[3])))
                .sum();
            assert!(
                alpha > 0 && difference * 100 <= alpha * 5,
                "{cmd:?}: alpha difference {difference}/{alpha}"
            );
        }
    }
}

#[test]
fn single_layer_placements_use_content_bounds_and_restore_exactly() {
    for is_text in [true, false] {
        for rotate in [false, true] {
            for direction in [false, true] {
                let before = fixture(is_text, !is_text, false);
                let l = before
                    .walk()
                    .into_iter()
                    .find(|l| l.text.is_some() || l.grid.is_some())
                    .unwrap();
                let id = l.id;
                let bounds = if let Some(t) = &l.text {
                    crate::text::bounds(t).unwrap()
                } else {
                    let points: Vec<_> = l
                        .grid
                        .as_ref()
                        .unwrap()
                        .lines()
                        .into_iter()
                        .flat_map(|l| [l.a, l.b])
                        .collect();
                    [
                        points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min),
                        points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min),
                        points
                            .iter()
                            .map(|p| p[0])
                            .fold(f64::NEG_INFINITY, f64::max),
                        points
                            .iter()
                            .map(|p| p[1])
                            .fold(f64::NEG_INFINITY, f64::max),
                    ]
                };
                let b = (
                    bounds[0].floor() as i32,
                    bounds[1].floor() as i32,
                    bounds[2].ceil() as i32,
                    bounds[3].ceil() as i32,
                );
                let (cmd, m) = if rotate {
                    (
                        Command::RotateLayer90 {
                            layer: id,
                            clockwise: direction,
                        },
                        canvas_ops::layer_rotate_matrix(b, direction),
                    )
                } else {
                    (
                        Command::FlipLayer {
                            layer: id,
                            horizontal: direction,
                        },
                        canvas_ops::layer_flip_matrix(b, direction),
                    )
                };
                let mut ed = Editor::new(before.clone());
                ed.apply(cmd).unwrap();
                let new = ed.doc.layer(id).unwrap();
                if let Some(t) = &l.text {
                    assert_text_formula(t, new.text.as_ref().unwrap(), m);
                }
                if let Some(g) = &l.grid {
                    assert_eq!(new.grid.as_deref(), g.transformed(m).as_ref());
                }
                assert_eq!(ed.doc.selection, before.selection);
                let after = ed.doc.clone();
                ed.undo().unwrap();
                assert_document(&ed.doc, &before);
                ed.redo().unwrap();
                assert_document(&ed.doc, &after);
            }
        }
    }
}

#[test]
fn foreign_or_invalid_grid_canvas_operations_are_atomic() {
    for foreign in [true, false] {
        for (cmd, _) in cases() {
            let mut doc = fixture(true, true, true);
            let id = doc
                .walk()
                .into_iter()
                .find(|l| l.grid.is_some())
                .unwrap()
                .id;
            let l = doc.layer_mut(id).unwrap();
            if foreign {
                l.foreign = Some(crate::layer::Foreign {
                    kind: crate::layer::VectorKind::Text,
                    tag: *b"text",
                    blocks: Vec::new(),
                });
            } else {
                Arc::make_mut(l.grid.as_mut().unwrap()).corners = [[0.; 2]; 4];
            }
            let before = doc.clone();
            let mut ed = Editor::new(doc);
            let state = ed.state_id();
            let error = ed.apply(cmd).unwrap_err().to_string();
            assert!(error.contains(if foreign {
                "unsupported vector"
            } else {
                "perspective grid"
            }));
            assert_eq!(state, ed.state_id());
            assert!(!ed.can_undo());
            assert_document(&ed.doc, &before);
        }
    }
}

struct DiskSpill {
    path: std::path::PathBuf,
    reads: Arc<std::sync::atomic::AtomicUsize>,
}
impl DiskSpill {
    fn new(reads: Arc<std::sync::atomic::AtomicUsize>) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sumi-canvas-spill-{}-{stamp}.bin",
            std::process::id()
        ));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        Self { path, reads }
    }
}
impl SpillStore for DiskSpill {
    fn put(&mut self, bytes: Vec<u8>) -> std::io::Result<u64> {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(&self.path)?;
        let id = file.metadata()?.len();
        file.write_all(&(bytes.len() as u64).to_le_bytes())?;
        file.write_all(&bytes)?;
        Ok(id)
    }
    fn get(&mut self, id: u64) -> std::io::Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut file = std::fs::File::open(&self.path)?;
        file.seek(SeekFrom::Start(id))?;
        let mut len = [0; 8];
        file.read_exact(&mut len)?;
        let mut bytes = vec![0; u64::from_le_bytes(len) as usize];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}
impl Drop for DiskSpill {
    fn drop(&mut self) {
        std::fs::remove_file(&self.path).unwrap();
    }
}

#[test]
fn canvas_and_layer_history_spilled_to_disk_is_bit_exact() {
    let mut ed = Editor::new(fixture(true, true, true));
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    ed.set_spill(Box::new(DiskSpill::new(reads.clone())), 0);
    let ids: Vec<_> = ed
        .doc
        .walk()
        .into_iter()
        .filter(|l| l.text.is_some() || l.grid.is_some())
        .map(|l| l.id)
        .collect();
    let mut commands: Vec<_> = cases().into_iter().map(|(c, _)| c).collect();
    for layer in ids {
        commands.extend([
            Command::FlipLayer {
                layer,
                horizontal: true,
            },
            Command::RotateLayer90 {
                layer,
                clockwise: false,
            },
        ]);
    }
    commands.push(Command::Deselect);
    let mut states = vec![ed.doc.clone()];
    for cmd in commands {
        ed.apply(cmd).unwrap();
        states.push(ed.doc.clone());
    }
    assert!(ed.spilled_steps() >= states.len() - 2);
    // The writer runs in the background: a record still waiting in its queue
    // is taken back from memory, which this test would count as "not read".
    ed.wait_for_spill();
    for expected in states[..states.len() - 1].iter().rev() {
        ed.undo().unwrap();
        assert_document(&ed.doc, expected);
    }
    let undo_reads = reads.load(std::sync::atomic::Ordering::Relaxed);
    assert!(undo_reads > 0);
    ed.wait_for_spill();
    for expected in &states[1..] {
        ed.redo().unwrap();
        assert_document(&ed.doc, expected);
    }
    assert!(reads.load(std::sync::atomic::Ordering::Relaxed) > undo_reads);
    assert!(ed.spill_error().is_none());
}

#[test]
fn legacy_text_and_grid_spill_markers_still_decode() {
    let doc = fixture(true, true, false);
    for l in doc.walk() {
        let (tag, payload) = if let Some(t) = &l.text {
            (12, crate::text::to_bytes(t))
        } else if let Some(g) = &l.grid {
            (13, serde_json::to_vec(g.as_ref()).unwrap())
        } else {
            continue;
        };
        let mut bytes = vec![tag];
        bytes.extend(l.id.to_le_bytes());
        bytes.push(1);
        bytes.extend((payload.len() as u64).to_le_bytes());
        bytes.extend(&payload);
        match spill::decode(&bytes).unwrap() {
            Revert::Text { text, .. } => {
                assert_eq!(text.as_deref(), crate::text::parse(&payload).as_ref())
            }
            Revert::Grid { grid, .. } => assert_eq!(
                grid.as_deref(),
                Some(&serde_json::from_slice::<PerspectiveGrid>(&payload).unwrap())
            ),
            _ => panic!(),
        }
    }
}

#[test]
fn trim_uses_soft_selection_bounds_and_translates_the_whole_tree() {
    let mut ed = Editor::new(fixture(true, true, true));
    let shape = added(&mut ed, json!({"op":"add_shape_layer"}));
    ed.apply(command(
        json!({"op":"add_figure","layer":shape,"rect":[6,8,15,18]}),
    ))
    .unwrap();
    let ruler = added(
        &mut ed,
        json!({"op":"add_perspective_ruler_layer","points":2}),
    );
    ed.doc.layer_mut(ruler).unwrap().props.visible = false;
    let mut mask = Mask::new();
    mask.set(5, 7, 0.25);
    mask.set(20, 26, 0.75);
    ed.doc.selection = Arc::new(mask);
    let before = ed.doc.clone();
    let mut ed = Editor::new(before.clone());
    ed.set_spill(Box::new(MemorySpill::default()), 0);
    ed.apply(command(json!({"op":"trim_canvas"}))).unwrap();
    assert_eq!((ed.doc.width, ed.doc.height), (16, 20));
    assert!(ed.doc.selection.bounds().is_none());
    let m = [1., 0., -5., 0., 1., -7.];
    for old in before.walk() {
        let new = ed.doc.layer(old.id).unwrap();
        if let Some(t) = &old.text {
            assert_text_formula(t, new.text.as_ref().unwrap(), m);
        } else if let Some(lw) = &old.linework {
            assert_eq!(new.linework.as_deref(), Some(&lw.transformed(m, true)));
        } else if let Some(g) = &old.grid {
            assert_eq!(new.grid.as_deref(), g.transformed(m).as_ref());
        } else if let Some(r) = &old.pers {
            assert_eq!(new.pers.as_deref(), r.transformed(m).as_ref());
        } else if !old.is_folder() {
            assert_eq!(new.tiles, canvas_ops::reframe(&old.tiles, 16, 20, -5, -7));
            assert_eq!(new.pixel(12, 12), old.pixel(17, 19));
        }
        if let Some(mask) = &old.mask {
            assert_eq!(
                *new.mask.as_ref().unwrap().hide,
                canvas_ops::reframe_mask(&mask.hide, 16, 20, -5, -7)
            );
        }
    }
    let after = ed.doc.clone();
    assert!(ed.apply(Command::TrimCanvas).is_err());
    ed.apply(Command::SelectAll).unwrap();
    ed.undo().unwrap();
    ed.undo().unwrap();
    assert!(!ed.can_undo());
    assert_document(&ed.doc, &before);
    ed.redo().unwrap();
    assert_document(&ed.doc, &after);
}

#[test]
fn trim_clips_bounds_to_canvas_and_rejects_disjoint_selection() {
    let mut ed = Editor::new(Document::new(10, 20, None).unwrap());
    ed.doc.selection = Arc::new(crate::selection::rect(-5., 7., 3., 30.));
    ed.apply(Command::TrimCanvas).unwrap();
    assert_eq!((ed.doc.width, ed.doc.height), (3, 13));
    ed.doc.selection = Arc::new(crate::selection::rect(-3., -3., -1., -1.));
    let before = ed.doc.clone();
    assert!(ed.apply(Command::TrimCanvas).is_err());
    assert_document(&ed.doc, &before);
}

#[test]
fn canvas_print_only_changes_requested_fields_and_can_spill() {
    let mut before = fixture(true, true, true);
    before.file_extra.flags = [184, 191];
    let mut ed = Editor::new(before.clone());
    ed.set_spill(Box::new(MemorySpill::default()), 0);
    ed.apply(command(
        json!({"op":"set_canvas_print","print":{"dpi":254.0,"unit":"mm"},
        "size":{"action":"resample","width":160,"height":120}}),
    ))
    .unwrap();
    let mut expected = before.clone();
    expected.resolution = 100 * 65536;
    expected.file_extra.flags = [3, 191];
    assert_document(&ed.doc, &expected);
    ed.apply(command(
        json!({"op":"set_canvas_print","print":{"dpi_unit":"ppcm"},
        "size":{"action":"resize","width":100,"height":60}}),
    ))
    .unwrap();
    assert_eq!(
        (ed.doc.width, ed.doc.height, ed.doc.file_extra.flags),
        (100, 60, [3, 1])
    );
    ed.undo().unwrap();
    assert_document(&ed.doc, &expected);
    ed.undo().unwrap();
    assert_document(&ed.doc, &before);
    ed.redo().unwrap();
    assert_document(&ed.doc, &expected);
}

#[test]
fn invalid_print_or_geometry_changes_nothing() {
    let before = fixture(true, false, true);
    let mut ed = Editor::new(before.clone());
    for (dpi, width) in [(0.0, 80), (-10., 80), (25401., 80), (300., 0)] {
        assert!(
            ed.apply(command(
                json!({"op":"set_canvas_print","print":{"dpi":dpi,"unit":"inch"},
            "size":{"action":"resample","width":width,"height":60}})
            ))
            .is_err()
        );
        assert_document(&ed.doc, &before);
        assert!(!ed.can_undo());
    }
}

#[test]
fn opposite_edges_translate_even_at_the_original_size_and_undo_exactly() {
    let before = fixture(true, true, true);
    let mut ed = Editor::new(before.clone());
    ed.apply(command(
        json!({"op":"extend_canvas","left":7,"right":-7,"top":-3,"bottom":3}),
    ))
    .unwrap();
    assert_eq!((ed.doc.width, ed.doc.height), (160, 120));
    assert!(ed.doc.selection_bounds().is_none());
    let shift = [1., 0., 7., 0., 1., -3.];
    for old in before.walk() {
        let new = ed.doc.layer(old.id).unwrap();
        if let Some(text) = &old.text {
            assert_text_formula(text, new.text.as_ref().unwrap(), shift);
        } else if let Some(grid) = &old.grid {
            assert_eq!(new.grid.as_deref(), grid.transformed(shift).as_ref());
        } else if let Some(lines) = &old.linework {
            assert_eq!(
                new.linework.as_deref(),
                Some(&lines.transformed(shift, true))
            );
        } else if !old.is_folder() {
            assert_eq!(new.pixel(24, 16), old.pixel(17, 19));
            assert_eq!(new.pixel(17, 19)[3], 0.0);
        }
        if let Some(mask) = &old.mask {
            assert_eq!(
                *new.mask.as_ref().unwrap().hide,
                canvas_ops::reframe_mask(&mask.hide, 160, 120, 7, -3)
            );
        }
    }
    let after = ed.doc.clone();
    ed.undo().unwrap();
    assert_document(&ed.doc, &before);
    ed.redo().unwrap();
    assert_document(&ed.doc, &after);
}

#[test]
fn canvas_edges_validate_before_modifying_layers_or_selection() {
    let before = fixture(false, false, true);
    let mut ed = Editor::new(before.clone());
    for (left, right) in [
        (-160, 0),
        (crate::document::MAX_SIDE as i32, 0),
        (i32::MAX, i32::MIN),
    ] {
        assert!(
            ed.apply(Command::ExtendCanvas {
                left,
                right,
                top: 0,
                bottom: 0
            })
            .is_err()
        );
        assert_document(&ed.doc, &before);
        assert!(!ed.can_undo());
    }
    ed.apply(command(
        json!({"op":"extend_canvas","right":10,"bottom":-19}),
    ))
    .unwrap();
    assert_eq!((ed.doc.width, ed.doc.height), (170, 101));
    ed.undo().unwrap();
    assert_document(&ed.doc, &before);
}
