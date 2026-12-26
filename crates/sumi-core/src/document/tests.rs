//! Compositing tests.

use super::*;

#[test]
fn plain_flatten_matches_rendering_over_transparency() {
    let mut doc = Document::new(770, 263, None).unwrap();
    let flat = Tile::filled([0.25, 0.5, 0.0, 0.75]);
    let mut raw = Tile::transparent();
    let mut seed = 0x19af345u32;
    for p in raw.raw_mut() {
        *p = std::array::from_fn(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) as u16
        });
    }
    raw.raw_mut()[0] = [123, 456, 789, 0];
    let layer = &mut doc.layers[0];
    for key in [(-1, 0), (0, 0), (1, 0), (3, 1), (4, 1)] {
        layer.tiles.insert(key, flat.clone());
    }
    layer.tiles.insert((0, 1), raw);
    layer.tiles.insert((2, 0), Tile::transparent());
    let got = doc.flattened_tiles();
    assert_eq!(got, doc.flattened_composite());
    assert!(got[&(0, 0)].shares_pixels(&flat));
    doc.layers[0].props.opacity = 0.625;
    assert_eq!(doc.flattened_tiles(), doc.flattened_composite());
    doc.layers[0].props.opacity = 1.0;
    doc.layers[0].props.visible = false;
    assert_eq!(doc.flattened_tiles(), doc.flattened_composite());
}

/// What the live preview shows is exactly what committing the stroke
/// gives — for plain and mixing tools alike.
#[test]
fn stroke_preview_matches_committed_stroke() {
    use crate::brush::{BrushParams, StrokePoint, ToolKind};
    use crate::command::{Command, Editor};
    use crate::stroke::StrokeBuilder;
    let mut doc = Document::new(300, 200, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    // something to mix with
    for y in 0..200 {
        for x in 120..160 {
            doc.layer_mut(id)
                .unwrap()
                .set_pixel(x, y, [0.1, 0.2, 0.7, 1.0]);
        }
    }
    let pts: Vec<StrokePoint> = (0..30)
        .map(|i| StrokePoint {
            x: 10.0 + i as f32 * 9.6,
            y: 20.0 + i as f32 * 5.5,
            pressure: 1.0 - i as f32 / 40.0,
            tip_angle: None,
        })
        .collect();
    for tool in ToolKind::ALL {
        let brush = BrushParams {
            size: 30.0,
            density: 0.7,
            color: Color([200, 30, 60]),
            ..tool.preset()
        };
        let mut builder = StrokeBuilder::new(brush.clone(), 300, 200).unwrap();
        for &p in &pts {
            builder.push(doc.layer(id).unwrap(), p).unwrap();
        }
        builder.finish(doc.layer(id).unwrap());
        let preview = builder.preview(id);
        let shown: Vec<Vec<u8>> = [(0, 0), (1, 0)]
            .iter()
            .map(|&k| doc.render_tile_rgba8(k, Some(&preview)))
            .collect();
        let mut ed = Editor::new(doc.clone());
        ed.apply(Command::Stroke {
            symmetry: None,
            layer: id,
            brush,
            points: pts.clone(),
            target: Default::default(),
        })
        .unwrap();
        let after = ed.document();
        assert_ne!(shown[0], doc.render_tile_rgba8((0, 0), None), "{tool:?}");
        assert_eq!(shown[0], after.render_tile_rgba8((0, 0), None), "{tool:?}");
        assert_eq!(shown[1], after.render_tile_rgba8((1, 0), None), "{tool:?}");
        assert_eq!(
            shown[1].len(),
            (300 - 256) * 200 * 4,
            "edge tile is cropped"
        );
    }
}

#[test]
fn clipping_layer_only_shows_over_its_base() {
    let mut doc = Document::new(8, 1, Some(Color::WHITE)).unwrap();
    let base = doc.layers[0].id;
    // Base: opaque black on pixels 0..4, nothing on 4..8.
    for x in 0..4 {
        doc.layer_mut(base)
            .unwrap()
            .set_pixel(x, 0, [0.0, 0.0, 0.0, 1.0]);
    }
    let red = doc.alloc_id();
    let mut l = Layer::new(red, "red");
    l.props.clipping = true;
    for x in 0..8 {
        l.set_pixel(x, 0, [1.0, 0.0, 0.0, 1.0]);
    }
    doc.layers.push(l);
    let px = doc.render_rgba8();
    assert_eq!(&px[0..4], &[255, 0, 0, 255], "red over the base");
    assert_eq!(&px[5 * 4..5 * 4 + 4], &[255, 255, 255, 255], "clipped away");
    // Hiding the base hides what is clipped to it.
    doc.layer_mut(base).unwrap().props.visible = false;
    assert_eq!(&doc.render_rgba8()[0..4], &[255, 255, 255, 255]);
    // A clipping layer at the bottom has nothing to clip to: drawn normally.
    doc.layers.remove(0);
    assert_eq!(&doc.render_rgba8()[5 * 4..5 * 4 + 4], &[255, 0, 0, 255]);
}

#[test]
fn rejects_bad_sizes() {
    assert!(Document::new(0, 10, None).is_err());
    assert!(Document::new(10, MAX_SIDE + 1, None).is_err());
}

#[test]
fn renders_paper_color() {
    let doc = Document::new(300, 2, Some(Color([10, 20, 30]))).unwrap();
    let px = doc.render_rgba8();
    assert_eq!(px.len(), 300 * 2 * 4);
    assert_eq!(&px[0..4], &[10, 20, 30, 255]);
    let last = px.len() - 4;
    assert_eq!(&px[last..], &[10, 20, 30, 255]);
}

#[test]
fn layer_opacity_and_visibility_apply() {
    let mut doc = Document::new(4, 4, Some(Color::WHITE)).unwrap();
    let id = doc.layers[0].id;
    doc.layer_mut(id)
        .unwrap()
        .set_pixel(1, 1, [0.0, 0.0, 0.0, 1.0]);
    doc.layer_mut(id).unwrap().props.opacity = 0.5;
    let px = doc.render_rgba8();
    let o = (4 + 1) * 4;
    assert_eq!(&px[o..o + 4], &[128, 128, 128, 255]);
    doc.layer_mut(id).unwrap().props.visible = false;
    assert_eq!(&doc.render_rgba8()[o..o + 4], &[255, 255, 255, 255]);
}

// ---- folders and masks ----

use crate::blend::{BlendMode, composite};
use crate::layer::LayerMask;
use crate::selection::Mask;

const GRAY: Px = [0.5, 0.5, 0.5, 1.0];
const TINT: Px = [0.2, 0.4, 0.9, 1.0];

/// A 4×1 canvas on white with `layers` (bottom to top).
fn doc_with(layers: Vec<Layer>) -> Document {
    let mut doc = Document::new(4, 1, Some(Color::WHITE)).unwrap();
    doc.layers = layers;
    doc
}

/// A raster layer filled with `p` on pixels `xs`.
fn filled(id: LayerId, p: Px, xs: std::ops::Range<i32>) -> Layer {
    let mut l = Layer::new(id, format!("L{id}"));
    for x in xs {
        l.set_pixel(x, 0, p);
    }
    l
}

fn rgba(doc: &Document, x: usize) -> [u8; 4] {
    let px = doc.render_rgba8();
    [px[x * 4], px[x * 4 + 1], px[x * 4 + 2], px[x * 4 + 3]]
}

/// `p` as a layer stores it (see [`crate::tile`]), over white.
fn over_white(p: Px) -> [u8; 4] {
    let p = crate::tile::round_trip(p);
    unpremultiply_u8(composite(BlendMode::Normal, [1.0; 4], p, 1.0))
}

#[test]
fn normal_folder_is_isolated_and_pass_through_is_not() {
    let child_mode = BlendMode::Multiply;
    let folder_mode = BlendMode::Screen;
    let mut child = filled(3, TINT, 0..4);
    child.props.blend = child_mode;
    child.props.opacity = 0.8;
    let mut folder = Layer::folder(2, "F", vec![child]);
    folder.props.blend = folder_mode;
    folder.props.opacity = 0.6;
    let gray = filled(1, GRAY, 0..4);
    let backdrop = composite(BlendMode::Normal, [1.0; 4], GRAY, 1.0);

    // normal: the child on a transparent buffer, then the folder's mode
    let doc = doc_with(vec![gray.clone(), folder.clone()]);
    let inner = composite(child_mode, [0.0; 4], TINT, 0.8);
    let want = composite(folder_mode, backdrop, inner, 0.6);
    assert_eq!(rgba(&doc, 0), unpremultiply_u8(want));

    // pass-through: the child right on the backdrop, mixed in by opacity;
    // the folder's own blend mode is not used
    folder.props.pass_through = true;
    let doc = doc_with(vec![gray, folder]);
    let on = composite(child_mode, backdrop, TINT, 0.8);
    let want: Px = std::array::from_fn(|c| backdrop[c] + (on[c] - backdrop[c]) * 0.6);
    assert_eq!(rgba(&doc, 0), unpremultiply_u8(want));
    assert_ne!(
        unpremultiply_u8(want),
        unpremultiply_u8(composite(folder_mode, backdrop, inner, 0.6))
    );
}

#[test]
fn hidden_or_transparent_folders_hide_their_layers() {
    for (visible, opacity, pass) in [(false, 1.0, false), (true, 0.0, false), (false, 1.0, true)] {
        let mut f = Layer::folder(2, "F", vec![filled(3, TINT, 0..4)]);
        f.props.visible = visible;
        f.props.opacity = opacity;
        f.props.pass_through = pass;
        let doc = doc_with(vec![filled(1, GRAY, 0..4), f]);
        assert_eq!(
            rgba(&doc, 0),
            over_white(GRAY),
            "{visible} {opacity} {pass}"
        );
    }
    // an empty folder draws nothing
    let doc = doc_with(vec![filled(1, GRAY, 0..2), Layer::folder(2, "F", vec![])]);
    assert_eq!(rgba(&doc, 0), over_white(GRAY));
    assert_eq!(rgba(&doc, 3), [255; 4]);
}

#[test]
fn clipping_works_among_siblings_inside_a_folder() {
    let red = [1.0, 0.0, 0.0, 1.0];
    let mut clip = filled(4, red, 0..4);
    clip.props.clipping = true;
    // base inside the folder covers pixels 0..2 only
    let folder = Layer::folder(2, "F", vec![filled(3, GRAY, 0..2), clip]);
    // the layer below the folder covers everything: clipping must not reach it
    let doc = doc_with(vec![filled(1, TINT, 0..4), folder]);
    assert_eq!(rgba(&doc, 0), over_white(red));
    assert_eq!(rgba(&doc, 3), over_white(TINT));
}

#[test]
fn clipping_at_the_bottom_of_a_folder_draws_normally() {
    let red = [1.0, 0.0, 0.0, 1.0];
    let mut c1 = filled(3, GRAY, 2..4);
    c1.props.clipping = true;
    let mut c2 = filled(4, red, 3..4);
    c2.props.clipping = true;
    let folder = Layer::folder(2, "F", vec![c1, c2]);
    // the layer below the folder only covers pixel 0
    let doc = doc_with(vec![filled(1, TINT, 0..1), folder]);
    assert_eq!(
        rgba(&doc, 2),
        over_white(GRAY),
        "not clipped to the layer below"
    );
    assert_eq!(
        rgba(&doc, 3),
        over_white(red),
        "the next clipping layer too"
    );
    assert_eq!(rgba(&doc, 1), [255; 4]);
}

#[test]
fn layers_clip_to_a_folder_and_folders_clip_to_layers() {
    let red = [1.0, 0.0, 0.0, 1.0];
    let mut folder = Layer::folder(2, "F", vec![filled(3, GRAY, 1..3)]);
    let mut clip = filled(4, red, 0..4);
    clip.props.clipping = true;
    let doc = doc_with(vec![filled(1, TINT, 0..1), folder.clone(), clip.clone()]);
    assert_eq!(rgba(&doc, 0), over_white(TINT));
    assert_eq!(rgba(&doc, 1), over_white(red));
    assert_eq!(rgba(&doc, 3), [255; 4]);
    // nothing clips to a pass-through folder: the layer above shows whole
    folder.props.pass_through = true;
    let doc = doc_with(vec![filled(1, TINT, 0..1), folder, clip]);
    assert_eq!(rgba(&doc, 0), over_white(red));
    assert_eq!(rgba(&doc, 3), over_white(red));

    // a folder clipped to the layer below
    let mut inner = Layer::folder(2, "F", vec![filled(3, red, 0..4)]);
    inner.props.clipping = true;
    let doc = doc_with(vec![filled(1, GRAY, 1..2), inner]);
    assert_eq!(rgba(&doc, 1), over_white(red));
    assert_eq!(rgba(&doc, 0), [255; 4]);
}

fn masked(values: [f32; 4]) -> LayerMask {
    let mut hide = Mask::new();
    for (x, v) in values.iter().enumerate() {
        hide.set(x as i32, 0, *v);
    }
    LayerMask {
        hide: Arc::new(hide),
        ..LayerMask::new()
    }
}

#[test]
fn masks_hide_hard_and_soft_and_can_be_switched_off() {
    let mut l = filled(1, [1.0, 0.0, 0.0, 1.0], 0..4);
    l.mask = Some(masked([1.0, 0.5, 0.0, 0.25]));
    let mut doc = Document::new(4, 1, None).unwrap();
    doc.layers = vec![l];
    let px = doc.render_rgba8();
    assert_eq!(&px[0..4], &[0, 0, 0, 0], "fully hidden");
    assert_eq!(&px[4..8], &[255, 0, 0, 128], "half hidden");
    assert_eq!(&px[8..12], &[255, 0, 0, 255], "visible");
    assert_eq!(&px[12..16], &[255, 0, 0, 191]);
    doc.layers[0].mask.as_mut().unwrap().enabled = false;
    assert_eq!(&doc.render_rgba8()[0..4], &[255, 0, 0, 255], "disabled");
}

#[test]
fn folder_masks_apply_to_normal_folders_only() {
    let mut f = Layer::folder(2, "F", vec![filled(3, GRAY, 0..4)]);
    f.mask = Some(masked([1.0, 0.0, 0.0, 0.0]));
    let doc = doc_with(vec![f.clone()]);
    assert_eq!(rgba(&doc, 0), [255; 4]);
    assert_eq!(rgba(&doc, 1), over_white(GRAY));
    // a pass-through folder uses its mask too
    f.props.pass_through = true;
    let doc = doc_with(vec![f]);
    assert_eq!(rgba(&doc, 0), [255; 4]);
    assert_eq!(rgba(&doc, 1), over_white(GRAY));
}

/// A mask on a pass-through folder brings back what is under the folder (not
/// transparency), by its strength times the folder's opacity.
#[test]
fn a_pass_through_folder_fades_to_its_backdrop_by_its_mask() {
    let red = [1.0, 0.0, 0.0, 1.0];
    let mut multiply = filled(3, GRAY, 0..4);
    multiply.props.blend = BlendMode::Multiply;
    let mut f = Layer::folder(2, "F", vec![multiply]);
    f.props.pass_through = true;
    f.mask = Some(masked([1.0, 0.5, 0.0, 0.0]));
    let doc = doc_with(vec![filled(1, red, 0..4), f.clone()]);
    assert_eq!(rgba(&doc, 0), over_white(red), "hidden: the layer below");
    let full = rgba(&doc, 2);
    assert!(full[0] < 255 && full[1] == 0, "multiplied: {full:?}");
    let half = i32::from(rgba(&doc, 1)[0]);
    assert!((half - (255 + i32::from(full[0])) / 2).abs() <= 1, "{half}");
    f.props.opacity = 0.0;
    f.mask = None;
    let doc = doc_with(vec![filled(1, red, 0..4), f]);
    assert_eq!(rgba(&doc, 2), over_white(red));
}

/// A hidden clipping layer above a pass-through folder must not
/// change the picture. It used to isolate the folder.
#[test]
fn a_hidden_clipping_layer_leaves_a_pass_through_folder_alone() {
    let mut multiply = filled(3, GRAY, 0..3);
    multiply.props.blend = BlendMode::Multiply;
    let mut f = Layer::folder(2, "F", vec![multiply]);
    f.props.pass_through = true;
    f.mask = Some(masked([1.0, 0.5, 0.0, 0.0]));
    let mut clip = filled(4, [1.0, 0.0, 0.0, 1.0], 0..4);
    clip.props.clipping = true;
    clip.props.visible = false;
    let without = doc_with(vec![filled(1, TINT, 0..4), f.clone()]).render_rgba8();
    let with = doc_with(vec![filled(1, TINT, 0..4), f, clip]).render_rgba8();
    assert_eq!(without, with);
}

#[test]
fn a_mask_hides_the_base_of_its_clipping_layers() {
    let mut base = filled(1, GRAY, 0..4);
    base.mask = Some(masked([1.0, 0.0, 0.0, 0.0]));
    let mut clip = filled(2, [1.0, 0.0, 0.0, 1.0], 0..4);
    clip.props.clipping = true;
    let doc = doc_with(vec![base, clip]);
    assert_eq!(rgba(&doc, 0), [255; 4]);
    assert_eq!(rgba(&doc, 1), [255, 0, 0, 255]);
}

#[test]
fn layer_tree_lookups() {
    let deep = Layer::folder(4, "Deep", vec![filled(5, GRAY, 0..1)]);
    let doc = doc_with(vec![
        filled(1, GRAY, 0..1),
        Layer::folder(2, "F", vec![filled(3, GRAY, 0..1), deep]),
    ]);
    assert_eq!(doc.path_of(5), Some(vec![1, 1, 0]));
    let loc = doc.location(5).unwrap();
    assert_eq!((loc.parent, loc.index, loc.depth), (Some(4), 0, 2));
    assert_eq!(doc.layer(5).unwrap().props.name, "L5");
    assert!(doc.raster(4).is_err() && doc.raster(5).is_ok());
    assert!(doc.contains(2, 5) && !doc.contains(4, 3));
    let ids: Vec<LayerId> = doc.walk().iter().map(|l| l.id).collect();
    assert_eq!(ids, [1, 2, 3, 4, 5]);
    let infos = doc.layer_infos();
    let i5 = infos.iter().find(|i| i.id == 5).unwrap();
    assert_eq!((i5.parent, i5.index, i5.depth), (Some(4), 0, 2));
    assert_eq!(infos[1].kind, crate::layer::LayerKind::Folder);
    assert_eq!(infos[1].children, 2);
    assert_eq!(doc.raster_count(), 3);
    let mut doc = doc;
    assert_eq!(doc.alloc_id(), 6, "ids stay unique across the tree");
}

/// The Normal fast path gives exactly what `composite` gives.
#[test]
fn normal_fast_path_is_bit_identical() {
    let mut seed = 12345u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        seed >> 8
    };
    for _ in 0..200_000 {
        let a = (next() % 32769) as u16;
        let c = |n: u32| (n % (u32::from(a) + 1)) as u16;
        let s = [c(next()), c(next()), c(next()), a];
        let da = (next() % 1001) as f32 / 1000.0;
        let dst = [da * 0.3, da * 0.9, da * (next() % 100) as f32 / 100.0, da];
        let op = (next() % 101) as f32 / 100.0;
        let want = composite(BlendMode::Normal, dst, crate::tile::expand(s), op);
        let got = normal_over(dst, s, op);
        assert_eq!(
            got.map(f32::to_bits),
            want.map(f32::to_bits),
            "{s:?} {dst:?} {op}"
        );
    }
}

#[test]
fn layer_effects_show_in_the_composite() {
    let mut doc = Document::new(64, 64, None).unwrap();
    for y in 16..48 {
        for x in 16..48 {
            doc.layers[0].set_pixel(x, y, [0.25, 0.25, 0.5, 0.5]);
        }
    }
    let plain = doc.render_rgba8();
    let at = |img: &[u8], x: usize, y: usize| img[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4].to_vec();
    // water fringe: the edge changes, the middle does not
    let mut fringe = doc.clone();
    fringe.layers[0].props.fringe = Some(crate::layer::Fringe {
        kind: "watr".into(),
        width: 3,
        strength: 100,
    });
    let f = fringe.render_rgba8();
    assert_ne!(at(&f, 17, 32), at(&plain, 17, 32), "edge unchanged");
    assert_eq!(at(&f, 32, 32), at(&plain, 32, 32), "middle changed");
    // binary color: everything full or empty
    let mut binary = doc.clone();
    binary.layers[0].props.binary = Some(crate::layer::BinaryColor {
        threshold: 40,
        extra: 0,
    });
    let b = binary.render_rgba8();
    assert!(
        b.iter().all(|&v| v == 0 || v == 255),
        "binary has partial values"
    );
    assert_eq!(at(&b, 32, 32)[3], 255);
}

#[test]
fn display_damage_lists_what_a_later_state_changed() {
    // 3×2 tiles; a layer with pixels in tiles (0,0), (1,0) and (2,1).
    let mut base = Document::new(700, 400, Some(Color::WHITE)).unwrap();
    let mut paint = Layer::new(2, "paint");
    for (x, y) in [(10, 10), (300, 10), (600, 300)] {
        paint.set_pixel(x, y, GRAY);
    }
    let mut masked_layer = Layer::new(3, "masked");
    masked_layer.set_pixel(10, 300, TINT);
    let mut hide = Mask::new();
    hide.set(10, 300, 0.5);
    masked_layer.mask = Some(LayerMask {
        hide: Arc::new(hide),
        ..LayerMask::new()
    });
    base.layers = vec![paint, Layer::folder(4, "F", vec![masked_layer])];
    let set = |keys: &[TileKey]| keys.iter().copied().collect::<HashSet<_>>();

    // A clone that nothing touched: nothing to redraw.
    let later = base.clone();
    assert_eq!(later.display_damage(&base), Some(HashSet::new()));

    // Pixels painted, a tile emptied, a mask value changed (inside a folder).
    let mut later = base.clone();
    later.layers[0].set_pixel(310, 20, TINT);
    later.layers[0].tiles.remove(&(2, 1));
    let child = &mut later.layers[1].children.as_mut().unwrap()[0];
    child.mask.as_mut().unwrap().hide_mut().set(20, 300, 1.0);
    assert_eq!(
        later.display_damage(&base),
        Some(set(&[(1, 0), (2, 1), (0, 1)]))
    );
    // Renaming, locking or folding does not change the picture.
    let mut later = base.clone();
    later.layers[0].props.name = "renamed".into();
    later.layers[0].props.locks.paint = true;
    later.layers[1].props.open = false;
    assert_eq!(later.display_damage(&base), Some(HashSet::new()));

    // A watercolor fringe reaches the neighbors that have pixels.
    let mut fringed = base.clone();
    fringed.layers[0].props.fringe = Some(crate::layer::Fringe {
        kind: "watr".into(),
        width: 5,
        strength: 100,
    });
    let mut later = fringed.clone();
    later.layers[0].set_pixel(20, 20, TINT);
    assert_eq!(later.display_damage(&fringed), Some(set(&[(0, 0), (1, 0)])));

    // Display settings, the tree and the canvas mean redrawing everything.
    let changes: [&dyn Fn(&mut Document); 6] = [
        &|d| d.layers[0].props.opacity = 0.5,
        &|d| d.layers[1].props.visible = false,
        &|d| d.layers.swap(0, 1),
        &|d| {
            d.layers[1].children.as_mut().unwrap()[0]
                .mask
                .as_mut()
                .unwrap()
                .enabled = false
        },
        &|d| d.background = None,
        &|d| d.effect_color = EffectColor::Vivid,
    ];
    for (i, change) in changes.iter().enumerate() {
        let mut later = base.clone();
        change(&mut later);
        assert_eq!(later.display_damage(&base), None, "change {i}");
    }
}
