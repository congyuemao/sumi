//! Tests that build `.sai2` files by hand (folders, masks, vector layers —
//! things sumi itself never writes) and look inside written files.
//!
//! The mask encoder below is ported from GrazySAI
//! (`crates/paint-formats/src/sai2_write.rs`, `encode_mpix`, commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9), MIT License, Copyright (c)
//! 2026 grazyping; see THIRD-PARTY-NOTICES.md.

use sumi_core::selection::Mask;
use sumi_core::{BlendMode, Color, Document, Layer, LayerMask};

use crate::container;
use crate::pixels::{BLOCK, SAI_ONE};
use crate::write::{BitWriter, Header, Record, assemble, encode_intg, encode_lpix, encode_plane};

const B: usize = BLOCK as usize;

#[test]
fn shared_flat_blocks_keep_holes_and_detach_on_edit() {
    use sumi_core::tile::{TILE, Tile};

    let mut doc = Document::new(6 * TILE as u32, TILE as u32, None).unwrap();
    let tiles = &mut doc.layers[0].tiles;
    for x in 0..6 {
        let mut tile = Tile::filled([0.125, 0.25, 0.0, 0.5]);
        for line in tile
            .raw_mut()
            .as_chunks_mut::<TILE>()
            .0
            .iter_mut()
            .skip(TILE - B)
        {
            match x {
                2 => line[B..B * 2].fill([0; 4]),
                3 => line[..B].fill([8192, 0, 0, 16384]),
                4 => line[TILE - 1] = [0, 0, 8192, 16384],
                5 => (),
                _ => line[..B].fill([0; 4]),
            }
        }
        tiles.insert((x, 0), tile);
    }
    let mut back = crate::load_bytes(&crate::save_bytes(&doc).unwrap())
        .unwrap()
        .doc;
    let tiles = &mut back.layers[0].tiles;
    assert_eq!(tiles, &doc.layers[0].tiles);
    assert!(tiles[&(0, 0)].shares_pixels(&tiles[&(1, 0)]));
    tiles.get_mut(&(0, 0)).unwrap().set(2, 3, [0.0; 4]);
    assert!(!tiles[&(0, 0)].shares_pixels(&tiles[&(1, 0)]));
    assert_eq!(tiles[&(1, 0)], doc.layers[0].tiles[&(1, 0)]);
}

/// A mask block `mpix` (one channel, 0..=0x4000) over `bw`×`bh` blocks from
/// the canvas corner. Empty blocks are skipped, the rest written as pictures
/// (as SAI does).
fn encode_mpix(hide: impl Fn(i32, i32) -> u16, bw: usize, bh: usize) -> Vec<u8> {
    let mut rows: Vec<Vec<u8>> = Vec::with_capacity(bh);
    for by in 0..bh {
        let mut row = Vec::new();
        let mut empty_run = 0usize;
        let flush_empty = |row: &mut Vec<u8>, run: &mut usize, bx_end: usize| {
            while *run > 0 {
                let n = (*run).min(65536);
                let start = bx_end - *run;
                row.extend([0xFF, (start & 0x0F) as u8]);
                row.extend(((n - 1) as u16).to_le_bytes());
                *run -= n;
            }
        };
        for bx in 0..bw {
            let mut v = vec![0u16; B * B];
            for y in 0..B {
                for x in 0..B {
                    v[y * B + x] = hide((bx * B + x) as i32, (by * B + y) as i32).min(SAI_ONE);
                }
            }
            if v.iter().all(|m| *m == 0) {
                empty_run += 1;
                continue;
            }
            flush_empty(&mut row, &mut empty_run, bx);
            let mut res = vec![0i32; B * B];
            for y in 0..B {
                let (mut left, mut up_left) = (0u16, 0u16);
                for x in 0..B {
                    let up = if y == 0 { 0 } else { v[(y - 1) * B + x] };
                    let predicted = left.wrapping_add(up).saturating_sub(up_left).min(SAI_ONE);
                    res[y * B + x] = i32::from(v[y * B + x]) - i32::from(predicted);
                    left = v[y * B + x];
                    up_left = up;
                }
            }
            let mut stream = Vec::new();
            let mut w = BitWriter::new(&mut stream);
            encode_plane(&mut w, res.into_iter());
            w.finish();
            row.extend([0xFF, 0xA0 | (bx & 0x0F) as u8]);
            row.extend((stream.len() as u16).to_le_bytes());
            row.extend(stream);
        }
        flush_empty(&mut row, &mut empty_run, bw);
        row.extend([0xFF, 0xF0 | (bw & 0x0F) as u8]);
        rows.push(row);
    }
    let mut out = b"dpcm".to_vec();
    for r in &rows {
        out.extend((r.len() as u32).to_le_bytes());
    }
    for r in rows {
        out.extend(r);
    }
    out
}

/// A layer described for a hand-made file.
struct Spec {
    name: &'static str,
    kind: &'static [u8; 4],
    depth: u8,
    blend: &'static [u8; 4],
    opacity: u32,
    visible: bool,
    clipping: bool,
    /// Every pixel of the layer (straight RGBA8 is enough here).
    fill: Option<[f32; 4]>,
    mask: Option<fn(i32, i32) -> u16>,
}

impl Spec {
    fn new(name: &'static str, kind: &'static [u8; 4], depth: u8) -> Self {
        Spec {
            name,
            kind,
            depth,
            blend: b"norm",
            opacity: 100,
            visible: true,
            clipping: false,
            fill: None,
            mask: None,
        }
    }
}

/// Build a file of `size`×`size` px from layer specs listed top to bottom.
fn build_file(size: u32, bg_code: u8, specs: &[Spec]) -> Vec<u8> {
    let (bw, bh) = ((size as usize).div_ceil(B), (size as usize).div_ceil(B));
    let rect = [0, 0, bw as i32, bh as i32];
    let n = specs.len() as u32;
    let mut blocks = vec![(
        *b"intg",
        0,
        encode_intg(
            &vec![0; (size * size * 4) as usize],
            size as usize,
            size as usize,
            4,
        ),
    )];
    let mut pixels = Vec::new();
    let mut masks = Vec::new();
    for (i, s) in specs.iter().enumerate() {
        let id = i as u32 + 2;
        let mut extra = Vec::new();
        if let Some(m) = s.mask {
            let mask_id = n + 2 + masks.len() as u32;
            let mut body = mask_id.to_le_bytes().to_vec();
            for v in rect {
                body.extend(v.to_le_bytes());
            }
            body.extend([1, 1, 1, 0]);
            extra.push((*b"lmsk", body));
            masks.push((mask_id, encode_mpix(m, bw, bh)));
        }
        let rec = Record {
            id,
            order: n - i as u32,
            kind: *s.kind,
            rect,
            blend: *s.blend,
            opacity: s.opacity,
            depth: s.depth,
            flags: [
                0,
                u8::from(s.visible),
                u8::from(s.clipping) | if s.kind == b"fold" { 0x40 } else { 0 },
            ],
            name: s.name,
            before: Vec::new(),
            extra,
        };
        blocks.push((*b"layr", id, rec.to_bytes()));
        if let Some(px) = s.fill {
            let mut l = Layer::new(1, s.name);
            for y in 0..size as i32 {
                for x in 0..size as i32 {
                    l.set_pixel(x, y, px);
                }
            }
            pixels.push((*b"lpix", id, encode_lpix(&l, bw, bh)));
        }
    }
    blocks.extend(pixels);
    blocks.extend(masks.into_iter().map(|(id, data)| (*b"mpix", id, data)));
    let header = Header {
        width: size,
        height: size,
        bg_code,
        bg_color: [0x80; 3],
        top_id: 2,
        active_grid: 0,
        active_pers: 0,
        active_symmetry: 0,
        flags: [0, 0],
        resolution: sumi_core::DEFAULT_RESOLUTION,
        effect_tag: *b"norm",
    };
    assemble(&header, &blocks)
}

#[test]
fn folders_are_read_as_a_tree() {
    let half = [0.5, 0.5, 0.5, 1.0];
    let specs = vec![
        Spec {
            fill: Some(half),
            ..Spec::new("Top", b"norm", 0)
        },
        Spec {
            opacity: 50,
            blend: b"pass",
            ..Spec::new("Folder", b"fold", 0)
        },
        Spec {
            opacity: 80,
            blend: b"mult",
            fill: Some(half),
            ..Spec::new("In1", b"norm", 1)
        },
        Spec {
            visible: false,
            blend: b"scrn",
            ..Spec::new("Sub", b"fold", 1)
        },
        Spec {
            fill: Some(half),
            ..Spec::new("Deep", b"norm", 2)
        },
        Spec {
            clipping: true,
            fill: Some(half),
            ..Spec::new("BottomClip", b"norm", 1)
        },
        Spec::new("Line", b"liwk", 0),
        Spec {
            blend: b"hue ",
            fill: Some(half),
            ..Spec::new("Hue", b"norm", 0)
        },
        Spec {
            clipping: true,
            ..Spec::new("Base clip", b"norm", 0)
        },
    ];
    let loaded = crate::load_bytes(&build_file(64, 0x01, &specs)).unwrap();
    let doc = &loaded.doc;
    assert_eq!(doc.background, Some(Color::WHITE));
    let names =
        |layers: &[Layer]| -> Vec<String> { layers.iter().map(|l| l.props.name.clone()).collect() };
    assert_eq!(
        names(&doc.layers),
        ["Base clip", "Hue", "Line", "Folder", "Top"]
    );
    let folder = &doc.layers[3];
    assert!(folder.is_folder() && folder.props.pass_through);
    assert_eq!(folder.props.opacity, 0.5);
    assert_eq!(names(folder.children()), ["BottomClip", "Sub", "In1"]);
    let sub = &folder.children()[1];
    assert!(sub.is_folder() && !sub.props.pass_through && !sub.props.visible);
    assert_eq!(sub.props.blend, BlendMode::Screen);
    assert_eq!(names(sub.children()), ["Deep"]);
    let in1 = &folder.children()[2];
    assert_eq!(
        (in1.props.opacity, in1.props.visible, in1.props.blend),
        (0.8, true, BlendMode::Multiply)
    );
    // flags are kept as they are: the renderer knows a clipping layer at the
    // bottom of a folder has nothing to clip to
    assert!(folder.children()[0].props.clipping);
    assert!(doc.layers[0].props.clipping);
    // SAI 2's later Hue mode is read (it used to fall back to Normal)
    assert_eq!(doc.layers[1].props.blend, BlendMode::Hue);
    assert!(doc.layers[2].tiles.is_empty());
    assert_eq!(doc.layers[2].kind(), sumi_core::LayerKind::Vector);
    assert_eq!(doc.layers[4].pixel(63, 63), half);
    assert_eq!(sub.children()[0].pixel(1, 1), half);
    let w = &loaded.warnings;
    assert_eq!(w.len(), 1, "{w:#?}");
    assert!(
        w.iter()
            .any(|s| s.to_string().starts_with("linework layer \"Line\" is kept")),
        "{w:#?}"
    );
    // ids are unique in the tree
    let mut ids: Vec<_> = doc.walk().iter().map(|l| l.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 9);
}

#[test]
fn layer_masks_are_read() {
    // left half hidden, right half half-hidden
    fn hide(x: i32, _y: i32) -> u16 {
        if x < 32 { SAI_ONE } else { 0x2000 }
    }
    let red = [1.0, 0.0, 0.0, 1.0];
    let specs = vec![
        Spec {
            mask: Some(hide),
            ..Spec::new("Folder", b"fold", 0)
        },
        Spec {
            fill: Some(red),
            mask: Some(hide),
            ..Spec::new("Masked", b"norm", 1)
        },
    ];
    let loaded = crate::load_bytes(&build_file(64, 0x00, &specs)).unwrap();
    assert_eq!(loaded.doc.background, None);
    assert!(loaded.warnings.is_empty(), "{:#?}", loaded.warnings);
    let f = &loaded.doc.layers[0];
    let l = &f.children()[0];
    assert_eq!(l.pixel(10, 10), red, "pixels are kept as they are");
    let m = l.mask.as_ref().unwrap();
    assert_eq!((m.value(10, 10), m.value(40, 10)), (1.0, 0.5));
    assert!(m.enabled);
    assert_eq!(m.flags, [1, 1, 1, 0]);
    assert_eq!(f.mask.as_ref().unwrap().value(10, 10), 1.0);
    // and it shows: the layer is half hidden on the right, the folder's
    // mask hides the same part again
    let px = loaded.doc.render_rgba8();
    let o = (10 * 64 + 40) * 4;
    assert_eq!(&px[o..o + 4], &[255, 0, 0, 64]);
    assert_eq!(&px[(10 * 64 + 10) * 4 + 3], &0);
}

/// A tree with pass-through and normal folders, clipping inside folders,
/// and hard, soft, empty and switched-off masks.
fn tree_doc() -> Document {
    let mut doc = Document::new(300, 90, Some(Color::WHITE)).unwrap();
    let base = doc.layers[0].id;
    for y in 0..90 {
        for x in 0..300 {
            doc.layers[0].set_pixel(x, y, [0.75, 0.625, 0.5, 1.0]);
        }
    }
    let fill = |doc: &mut Document, name: &str, p: [f32; 4], xs: std::ops::Range<i32>| {
        let mut l = Layer::new(doc.alloc_id(), name);
        for y in 10..80 {
            for x in xs.clone() {
                l.set_pixel(x, y, p);
            }
        }
        l
    };
    let a = fill(&mut doc, "a", [0.125, 0.25, 0.625, 1.0], 20..200);
    let mut clip = fill(&mut doc, "clip", [0.5, 0.0, 0.0, 0.5], 0..300);
    clip.props.clipping = true;
    clip.props.blend = BlendMode::Multiply;
    let mut b = fill(&mut doc, "b", [0.0, 0.375, 0.0, 0.75], 150..290);
    let mut hard = Mask::new();
    let mut soft = Mask::new();
    for y in 0..90 {
        for x in 0..300 {
            if x < 170 {
                hard.set(x, y, 1.0);
            }
            soft.set(x, y, (x as f32 / 300.0 * 16384.0).round() / 16384.0);
        }
    }
    hard.prune();
    b.mask = Some(LayerMask {
        hide: std::sync::Arc::new(hard),
        ..LayerMask::new()
    });
    let mut inner = Layer::folder(doc.alloc_id(), "inner", vec![a, clip]);
    inner.props.blend = BlendMode::Overlay;
    inner.props.opacity = 0.75;
    inner.mask = Some(LayerMask {
        hide: std::sync::Arc::new(soft),
        enabled: false,
        flags: [1, 0, 1, 0],
        blocks: Vec::new(),
    });
    let mut empty_mask = fill(&mut doc, "empty mask", [0.875, 0.875, 0.0, 1.0], 250..260);
    empty_mask.mask = Some(LayerMask::new());
    let mut pass = Layer::folder(doc.alloc_id(), "pass", vec![inner, b, empty_mask]);
    pass.props.pass_through = true;
    pass.props.opacity = 0.9;
    let empty = Layer::folder(doc.alloc_id(), "empty folder", vec![]);
    doc.layers.push(pass);
    doc.layers.push(empty);
    assert_eq!(doc.layers[0].id, base);
    doc
}

fn same_tree(a: &[Layer], b: &[Layer]) {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        assert_eq!(x.props.name, y.props.name);
        assert_eq!(x.props.blend, y.props.blend, "{}", x.props.name);
        assert_eq!(x.props.opacity, y.props.opacity, "{}", x.props.name);
        assert_eq!(x.props.visible, y.props.visible);
        assert_eq!(x.props.clipping, y.props.clipping);
        assert_eq!(x.props.pass_through, y.props.pass_through);
        assert_eq!(x.is_folder(), y.is_folder());
        assert_eq!(x.tiles, y.tiles, "{}", x.props.name);
        assert_eq!(x.mask, y.mask, "{}", x.props.name);
        same_tree(x.children(), y.children());
    }
}

#[test]
fn folders_and_masks_survive_a_round_trip() {
    let doc = tree_doc();
    let file = crate::save_bytes(&doc).unwrap();
    let back = crate::load_bytes(&file).unwrap();
    assert!(back.warnings.is_empty(), "{:#?}", back.warnings);
    same_tree(&doc.layers, &back.doc.layers);
    assert_eq!(back.doc.render_rgba8(), doc.render_rgba8());
    // saving again gives the same bytes
    assert_eq!(crate::save_bytes(&back.doc).unwrap(), file);
    // the records: folders before their children, depths, pass, masks
    let info = container::parse(&file).unwrap();
    let rows: Vec<(String, String, u8, String)> = info
        .layers
        .iter()
        .map(|l| (l.name.clone(), l.kind.clone(), l.depth, l.blend.clone()))
        .collect();
    let want = [
        ("empty folder", "fold", 0, "norm"),
        ("pass", "fold", 0, "pass"),
        ("empty mask", "norm", 1, "norm"),
        ("b", "norm", 1, "norm"),
        ("inner", "fold", 1, "over"),
        ("clip", "norm", 2, "mult"),
        ("a", "norm", 2, "norm"),
        ("图层1", "norm", 0, "norm"),
    ];
    let want: Vec<(String, String, u8, String)> = want
        .iter()
        .map(|(a, b, c, d)| (a.to_string(), b.to_string(), *c, d.to_string()))
        .collect();
    assert_eq!(rows, want);
    // mask blocks are numbered after the layers, in record order
    let masks: Vec<u32> = info
        .layers
        .iter()
        .filter_map(|l| l.mask.map(|m| m.0))
        .collect();
    assert_eq!(masks, [10, 11, 12]);
    assert_eq!(info.layers[4].mask.unwrap().2, [1, 0, 1, 0], "flags kept");
    assert!(info.layers[4].mask_disabled);
    assert!(!info.layers[3].mask_disabled);
    let lpix = info.entries.iter().filter(|e| &e.tag == b"lpix").count();
    let mpix = info.entries.iter().filter(|e| &e.tag == b"mpix").count();
    assert_eq!((lpix, mpix), (5, 3), "folders have no pixels");
}

#[test]
fn the_mask_encoder_matches_grazysai() {
    fn hide(x: i32, y: i32) -> u16 {
        if x >= 300 || y >= 100 {
            return 0; // outside the canvas: never stored
        }
        match (x / 40, y / 40) {
            (0, _) => 0,
            (1, 0) => SAI_ONE,
            _ => ((x * 37 + y * 11) % 0x4001) as u16,
        }
    }
    let (w, h) = (300usize, 100usize);
    let mut mask = Mask::new();
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let v = hide(x, y);
            if v != 0 {
                mask.set(x, y, f32::from(v) / f32::from(SAI_ONE));
            }
        }
    }
    let (bw, bh) = (w.div_ceil(B), h.div_ceil(B));
    assert_eq!(
        crate::write::encode_mpix(&mask, bw, bh),
        encode_mpix(hide, bw, bh)
    );
}

#[test]
fn too_deep_folders_are_refused_when_saving() {
    let mut doc = Document::new(16, 16, None).unwrap();
    let mut l = Layer::new(doc.alloc_id(), "leaf");
    for _ in 0..=sumi_core::document::MAX_DEPTH {
        l = Layer::folder(doc.alloc_id(), "f", vec![l]);
    }
    doc.layers.push(l);
    let err = crate::save_bytes(&doc).unwrap_err();
    assert!(err.to_string().contains("nested"), "{err}");
}

#[test]
fn hundred_thousand_pixel_square_strokes_undo_redo_and_native_round_trip() {
    use sumi_core::{BrushParams, Command, Editor, StrokePoint, Target, ToolKind};
    let doc = Document::new(100_000, 100_000, None).unwrap();
    let id = doc.layers[0].id;
    assert!(doc.layers[0].tiles.is_empty());
    let mut ed = Editor::new(doc);
    for coordinate in [8.0, 99_990.0] {
        ed.apply(Command::Stroke {
            layer: id,
            target: Target::Pixels,
            symmetry: None,
            brush: BrushParams {
                size: 4.0,
                ..ToolKind::Pencil.preset()
            },
            points: vec![StrokePoint {
                x: coordinate,
                y: coordinate,
                pressure: 1.0,
                tip_angle: None,
            }],
        })
        .unwrap();
    }
    assert_eq!(ed.document().layers[0].tiles.len(), 2);
    ed.undo().unwrap();
    assert_eq!(ed.document().layers[0].tiles.len(), 1);
    assert_eq!(ed.document().layers[0].pixel(99_990, 99_990), [0.; 4]);
    ed.redo().unwrap();
    let path =
        std::env::temp_dir().join(format!("sumi-square-roundtrip-{}.sai2", std::process::id()));
    crate::save(ed.document(), &path).unwrap();
    let file_size = path.metadata().unwrap().len();
    eprintln!("100000-square sparse native file: {file_size} bytes");
    let back = crate::load(&path).unwrap().doc;
    std::fs::remove_file(path).unwrap();
    assert!(
        (600_000_000..650_000_000).contains(&file_size),
        "{file_size} bytes"
    );
    assert_eq!((back.width, back.height), (100_000, 100_000));
    assert_eq!(back.layers[0].tiles.len(), 2);
    for coordinate in [8, 99_990] {
        assert!(back.layers[0].pixel(coordinate, coordinate)[3] > 0.0);
        let key = sumi_core::tile::tile_key(coordinate, coordinate);
        let orig = &ed.document().layers[0].tiles[&key];
        let loaded = &back.layers[0].tiles[&key];
        assert!(orig.raw().iter().zip(loaded.raw()).all(|(a, b)| {
            a.iter()
                .zip(b)
                .all(|(&v, &encoded)| v.div_ceil(2) * 2 == encoded)
        }));
    }
}

#[test]
fn large_canvas_loads_but_dense_flattened_decode_observes_allocation_limit() {
    let header = Header {
        width: 100_000,
        height: 100_000,
        bg_code: 0x01,
        bg_color: [0x80; 3],
        top_id: 0,
        active_grid: 0,
        active_pers: 0,
        active_symmetry: 0,
        flags: [0, 0],
        resolution: sumi_core::DEFAULT_RESOLUTION,
        effect_tag: *b"norm",
    };
    let file = assemble(&header, &[]);
    assert!(container::parse(&file).is_ok(), "SAI allows it");
    assert!(crate::load_bytes(&file).is_ok());
    let err = crate::read_flattened(&file).unwrap_err();
    assert!(
        matches!(err, crate::Error::Notice(sumi_core::Notice::OutOfMemory(_))),
        "{err}"
    );
}

#[test]
fn failed_streamed_save_preserves_target_and_removes_its_temporary_file() {
    use std::io::Write;

    let dir = std::env::temp_dir().join(format!("sumi-native-atomic-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("drawing.sai2");
    let mut doc = Document::new(33, 19, None).unwrap();
    doc.layers[0].set_pixel(4, 7, [1., 0., 0., 1.]);
    crate::save(&doc, &path).unwrap();
    let result = crate::write_atomic_result(&path, |file| {
        file.write_all(b"unfinished replacement")?;
        Err(std::io::Error::other("injected encoding error").into())
    });
    assert!(result.is_err());
    let original = crate::load(&path).unwrap();
    assert_eq!(original.doc.layers[0].pixel(4, 7), [1., 0., 0., 1.]);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn written_header_and_table_follow_sai_layout() {
    let mut doc = Document::new(600, 520, Some(Color([10, 20, 30]))).unwrap();
    let id = doc.alloc_id();
    doc.layers.push(Layer::new(id, "Second"));
    doc.layers[0].set_pixel(5, 5, [0.25, 0.5, 0.0, 0.5]);
    let file = crate::save_bytes(&doc).unwrap();
    assert_eq!(&file[0..16], b"SAI-CANVAS-TYPE0");
    assert_eq!(&file[0x10..0x14], &[0, 0x21, 0, 0]);
    assert_eq!(
        &file[0x38..0x40],
        &[10, 20, 30, 0xFF, b'n', b'o', b'r', b'm']
    );
    assert_eq!(
        u32::from_le_bytes(file[0x1c..0x20].try_into().unwrap()),
        (96.0f64 / 2.54 * 65536.0).round() as u32
    );
    let info = container::parse(&file).unwrap();
    let tags: Vec<(&[u8], u32)> = info.entries.iter().map(|e| (&e.tag[..], e.id)).collect();
    assert_eq!(
        tags,
        [
            (&b"thum"[..], 0),
            (b"intg", 0),
            (b"layr", id),
            (b"layr", doc.layers[0].id),
            (b"lpix", id),
            (b"lpix", doc.layers[0].id)
        ]
    );
    // header 0x24: the top layer's id; layer records top to bottom
    assert_eq!(u32::from_le_bytes(file[0x24..0x28].try_into().unwrap()), id);
    assert_eq!(info.layers[0].name, "Second");
    assert_eq!(info.layers[1].name, "图层1");
    assert_eq!(info.layers[1].block_rect, [0, 0, 19, 17]);
    assert!(info.entries.iter().all(|e| e.offset % 4 == 0));
    // the thumbnail: 300×260 (halved once), close to the flattened picture
    let thum = info.entries[0].data(&file);
    assert_eq!(
        &thum[0..12],
        &[44, 1, 0, 0, 4, 1, 0, 0, b'j', b's', b's', b'f']
    );
    let (tw, th, rgb) = crate::jssf::decode(&thum[12..]).unwrap();
    assert_eq!((tw, th), (300, 260));
    let (_, _, want) = crate::jssf::thumbnail(&doc.render_rgba8(), 600, 520, 1);
    let mean = rgb
        .iter()
        .zip(&want)
        .map(|(a, b)| u32::from(a.abs_diff(*b)))
        .sum::<u32>() as f64
        / want.len() as f64;
    assert!(mean < 2.0, "mean thumbnail difference {mean}");
    // small canvases get no thumbnail, like SAI 2017
    let small = crate::save_bytes(&Document::new(511, 100, None).unwrap()).unwrap();
    let info = container::parse(&small).unwrap();
    assert_eq!(&info.entries[0].tag, b"intg");
}

#[test]
fn intg_channels_follow_the_header_background() {
    for bg in [None, Some(Color::WHITE)] {
        let mut doc = Document::new(70, 300, bg).unwrap();
        doc.layers[0].set_pixel(3, 299, [0.2, 0.1, 0.0, 0.4]);
        let file = crate::save_bytes(&doc).unwrap();
        let info = container::parse(&file).unwrap();
        let intg = info
            .entries
            .iter()
            .find(|e| &e.tag == b"intg")
            .unwrap()
            .data(&file);
        let planes = if bg.is_some() { 3 } else { 4 };
        let img = crate::pixels::decode_intg_planes(intg, 70, 300, planes).unwrap();
        assert_eq!(img, doc.render_rgba8());
    }
}

/// Everything sumi keeps without understanding it survives a save and a
/// load unchanged: vector layers with their table blocks, locks and flags,
/// paper, layer effects, unknown nested and table blocks, header fields.
#[test]
fn foreign_data_survives_a_round_trip() {
    use std::sync::Arc;
    use sumi_core::{
        BinaryColor, EffectColor, Foreign, Fringe, LayerKind, Locks, PaperTexture, RawBlock,
        VectorKind,
    };
    let raw = |tag: &[u8; 4], data: &[u8]| RawBlock {
        tag: *tag,
        data: Arc::from(data),
    };
    let mut doc = Document::new(70, 40, Some(Color::WHITE)).unwrap();
    doc.resolution = 1_234_567;
    doc.effect_color = EffectColor::Deep;
    doc.file_extra.flags = [1, 0];
    doc.file_extra
        .blocks
        .push((raw(b"zdoc", &[9, 8, 7, 6, 5]), 777));
    {
        let base = &mut doc.layers[0];
        base.set_pixel(3, 4, [0.5, 0.25, 0.0, 1.0]);
        base.props.locks = Locks {
            alpha: true,
            position: true,
            ..Locks::default()
        };
        base.props.selection_source = true;
        base.props.paper = Some(PaperTexture {
            name: "Water Color 2".into(),
            strength: 40,
            scale: 150,
            flag: 1,
        });
        base.props.fringe = Some(Fringe {
            kind: "watr".into(),
            width: 3,
            strength: 70,
        });
        base.props.binary = Some(BinaryColor {
            threshold: 60,
            extra: 5,
        });
        base.file_extra.nested.push(raw(b"zzzz", &[1, 2, 3, 4]));
        base.file_extra.bits = [0x08, 0x02, 0x80];
    }
    let mut line = Layer::new(10, "pen");
    line.foreign = Some(Foreign {
        kind: VectorKind::Linework,
        tag: *b"liwk",
        // table blocks are padded to 4 bytes in the file, so their length
        // reads back rounded up; SAI's own blocks are self-delimiting
        blocks: vec![raw(b"liwk", b"strk-not-really-strokes!")],
    });
    let mut text = Layer::new(11, "words");
    text.foreign = Some(Foreign {
        kind: VectorKind::Text,
        tag: *b"text",
        blocks: vec![raw(b"text", &[0, 1, 2, 3, 4, 5, 6, 7])],
    });
    text.props.clipping = true;
    let mut folder = Layer::folder(12, "closed", vec![line, text]);
    folder.props.open = false;
    doc.layers.push(folder);

    let bytes = crate::save_bytes(&doc).unwrap();
    // the file: kinds in the layer records, content blocks under the layer
    let info = container::parse(&bytes).unwrap();
    let kinds: Vec<&str> = info.layers.iter().map(|l| l.kind.as_str()).collect();
    assert_eq!(kinds, ["fold", "text", "liwk", "norm"]);
    let liwk = &info.layers[2];
    assert_eq!(
        info.entry(b"liwk", liwk.id).unwrap().data(&bytes),
        b"strk-not-really-strokes!"
    );
    assert!(
        info.entry(b"lpix", liwk.id).is_none(),
        "vector layers have no lpix"
    );
    assert_eq!(info.layers[3].flags, [0x08 | 0x05, 0x02 | 0x81, 0x80]);
    assert_eq!(info.layers[0].flags[2] & 0x40, 0, "folder written closed");
    assert_eq!(info.resolution, 1_234_567);
    assert_eq!(&info.effect_tag, b"deep");
    assert_eq!(
        info.entry(b"zdoc", 777).unwrap().data(&bytes)[..5],
        [9, 8, 7, 6, 5]
    );

    let back = crate::load_bytes(&bytes).unwrap();
    let d = &back.doc;
    assert_eq!(d.resolution, 1_234_567);
    assert_eq!(d.effect_color, EffectColor::Deep);
    assert_eq!(d.file_extra.flags, [1, 0]);
    assert_eq!(d.file_extra.blocks.len(), 1);
    assert_eq!(&d.file_extra.blocks[0].0.data[..5], &[9, 8, 7, 6, 5]);
    let base = &d.layers[0];
    assert_eq!(base.props, doc.layers[0].props);
    assert_eq!(base.file_extra, doc.layers[0].file_extra);
    assert_eq!(base.pixel(3, 4), doc.layers[0].pixel(3, 4));
    let f = &d.layers[1];
    assert!(!f.props.open);
    let kids = f.children();
    assert_eq!(kids[0].kind(), LayerKind::Vector);
    assert_eq!(kids[0].foreign, doc.layers[1].children()[0].foreign);
    assert_eq!(kids[1].foreign, doc.layers[1].children()[1].foreign);
    assert!(kids[1].props.clipping);
    assert!(
        back.warnings
            .iter()
            .any(|w| w.to_string().contains("linework layer \"pen\"")),
        "{:?}",
        back.warnings
    );
    // and a second round is byte for byte the same file
    assert_eq!(crate::save_bytes(d).unwrap(), bytes);
}

/// A pen layer is written as SAI writes one (kind `liwk`, its objects in a
/// `liwk` block, no pixels) and comes back with the same objects and the
/// same drawn pixels; it also survives a recovery snapshot.
#[test]
fn pen_layers_round_trip() {
    use sumi_core::linework::{PenNode, PenStyle};
    use sumi_core::{Command, Editor, Outcome};
    let mut ed = Editor::new(Document::new(200, 120, Some(Color::WHITE)).unwrap());
    let Ok(Outcome::LayerAdded { layer }) = ed.apply(Command::AddPenLayer {
        name: Some("线稿".into()),
        above: None,
        parent: None,
    }) else {
        panic!("no pen layer");
    };
    let mut nodes: Vec<PenNode> = [(20.0, 20.0), (100.0, 90.0), (180.0, 30.0)]
        .iter()
        .map(|&(x, y)| PenNode::at(x, y))
        .collect();
    nodes[0].pressure = 0.3;
    nodes[1].sharp = true;
    ed.apply(Command::PenPath {
        symmetry: None,
        layer,
        nodes,
        closed: false,
        style: PenStyle {
            color: Color([30, 60, 200]),
            size: 5.0,
            min_density: 0.4,
            binary: true,
            ..PenStyle::default()
        },
        curve: sumi_core::linework::PenCurve::Ver1,
    })
    .unwrap();
    let doc = ed.document();
    let bytes = crate::save_bytes(doc).unwrap();
    let back = crate::load_bytes(&bytes).unwrap().doc;
    let (a, b) = (doc.layer(layer).unwrap(), &back.layers[1]);
    assert_eq!(b.props.name, "线稿");
    assert_eq!(a.linework, b.linework);
    assert!(b.foreign.is_none());
    assert_eq!(a.tiles.len(), b.tiles.len());
    for (k, t) in &a.tiles {
        assert_eq!(t.raw(), b.tiles[k].raw());
    }
    // the file has the pen layer's block and no pixels for it
    let info = crate::container::parse(&bytes).unwrap();
    let li = info.layers.iter().find(|l| l.name == "线稿").unwrap();
    assert_eq!(li.kind, "liwk");
    assert!(
        info.entries
            .iter()
            .any(|e| e.id == li.id && e.tag == *b"liwk")
    );
    assert!(
        !info
            .entries
            .iter()
            .any(|e| e.id == li.id && e.tag == *b"lpix")
    );
    // recovery snapshot
    let snap = crate::snapshot::decode(&crate::snapshot::encode(doc).unwrap()).unwrap();
    assert_eq!(snap.layer(layer).unwrap().linework, a.linework);
}

#[test]
fn transformed_ink_and_fill_round_trip_sai2() {
    use std::sync::Arc;
    use sumi_core::linework::{PenNode, PenStyle, Style, model::RawProp};
    use sumi_core::{Command, Editor, Outcome};
    let mut ed = Editor::new(Document::new(128, 128, None).unwrap());
    let Outcome::LayerAdded { layer: pen } = ed
        .apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!("expected an ink layer")
    };
    ed.apply(Command::PenPath {
        layer: pen,
        nodes: vec![PenNode::at(10., 15.), PenNode::at(32., 24.)],
        style: PenStyle::default(),
        closed: false,
        curve: Default::default(),
        symmetry: None,
    })
    .unwrap();
    let Outcome::LayerAdded { layer: fill } = ed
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
        layer: fill,
        rect: [10., 20., 50., 40.],
        kind: Default::default(),
        color: Color::BLACK,
        symmetry: None,
    })
    .unwrap();
    // Simulate an old ink object whose implicit default width has no inkd record.
    let mut doc = ed.document().clone();
    let ink = Arc::make_mut(doc.layer_mut(pen).unwrap().linework.as_mut().unwrap());
    let Style::Ink(style) = &mut ink.shapes[0].style else {
        unreachable!()
    };
    style.has_inkd = false;
    style.extra.push(RawProp {
        tag: *b"test",
        body: vec![4, 9, 7],
    });
    let baseline = crate::load_bytes(&crate::save_bytes(&doc).unwrap())
        .unwrap()
        .doc;
    for keep in [false, true] {
        let mut ed = Editor::new(baseline.clone());
        for layer in [pen, fill] {
            ed.apply(Command::MovePixels {
                layer,
                dx: 5,
                dy: -2,
            })
            .unwrap();
            ed.apply(Command::TransformLayer {
                layer,
                matrix: Some([2., 0., 1., 0., 2., -1.]),
                scale_x: None,
                scale_y: None,
                rotate_degrees: None,
                translate_x: None,
                translate_y: None,
                center: None,
                nodes: vec![sumi_core::linework::geometry::NodeRef {
                    path: ed
                        .document()
                        .layer(layer)
                        .unwrap()
                        .linework
                        .as_ref()
                        .unwrap()
                        .shapes[0]
                        .paths[0]
                        .id,
                    node: 0,
                }],
                keep_line_width: keep,
                mode: Default::default(),
            })
            .unwrap();
        }
        let live = ed.document();
        let loaded = crate::load_bytes(&crate::save_bytes(live).unwrap())
            .unwrap()
            .doc;
        for id in [pen, fill] {
            let a = live.layer(id).unwrap();
            let b = loaded.layer(id).unwrap();
            assert_eq!(a.linework, b.linework);
            assert_eq!(a.tiles, b.tiles);
        }
        let w = loaded.layer(pen).unwrap().linework.as_ref().unwrap();
        let Style::Ink(ink) = &w.shapes[0].style else {
            unreachable!()
        };
        assert_eq!(ink.size, if keep { 1. } else { 2. });
        assert_eq!(ink.has_inkd, !keep);
        assert_eq!(ink.extra[0].body, [4, 9, 7]);
    }
}

#[test]
fn bezier_pen_handles_round_trip_sai2() {
    use sumi_core::linework::{CurveType, PenCurve, PenNode, PenStyle, pen_nodes};
    use sumi_core::{Command, Editor, Outcome};
    let mut ed = Editor::new(Document::new(200, 120, None).unwrap());
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!("no layer")
    };
    let mut a = PenNode::at(20.0, 30.0);
    a.handle_in = Some([12.0, 14.0]);
    a.handle_out = Some([80.0, 100.0]);
    let mut b = PenNode::at(170.0, 80.0);
    b.handle_in = Some([130.0, 10.0]);
    b.handle_out = Some([180.0, 90.0]);
    let mut nodes = vec![a, b];
    ed.apply(Command::PenPath {
        symmetry: None,
        layer,
        nodes: nodes.clone(),
        closed: false,
        style: PenStyle::default(),
        curve: PenCurve::Bezier,
    })
    .unwrap();
    let bytes = crate::save_bytes(ed.document()).unwrap();
    let back = crate::load_bytes(&bytes).unwrap().doc;
    let w = back
        .layers
        .iter()
        .find_map(|l| l.linework.as_ref())
        .unwrap();
    let p = &w.shapes[0].paths[0];
    assert_eq!(p.curve, CurveType::Bezier);
    let before = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_ref()
        .unwrap();
    for (expected, native) in nodes.iter_mut().zip(&before.shapes[0].paths[0].points) {
        expected.id = Some(native.id);
        expected.density_pressure = Some(1.0);
    }
    assert_eq!(pen_nodes(p), nodes);
}

#[test]
fn edited_print_settings_survive_sai2_header_round_trip() {
    use sumi_core::command::{DensityUnit, LengthUnit, PrintSettings};
    use sumi_core::{Command, Editor};
    let mut ed = Editor::new(Document::new(16, 12, None).unwrap());
    ed.apply(Command::SetCanvasPrint {
        print: PrintSettings {
            dpi: Some(254.),
            unit: Some(LengthUnit::Inch),
            dpi_unit: Some(DensityUnit::Ppcm),
        },
        size: None,
    })
    .unwrap();
    let bytes = crate::save_bytes(ed.document()).unwrap();
    assert_eq!(&bytes[0x12..0x14], &[1, 1]);
    assert_eq!(&bytes[0x1c..0x20], &(100_u32 * 65536).to_le_bytes());
    let doc = crate::load_bytes(&bytes).unwrap().doc;
    assert_eq!(
        (doc.width, doc.height, doc.resolution, doc.file_extra.flags),
        (16, 12, 6553600, [1, 1])
    );
}

#[test]
fn sparse_file_ids_and_header_references_round_trip() {
    let mut file = build_file(
        2,
        0,
        &[
            Spec::new("Top", b"norm", 0),
            Spec::new("Sym", b"symm", 0),
            Spec::new("Bottom", b"norm", 0),
        ],
    );
    let original = container::parse(&file).unwrap();
    // Start from a hand-built fixture independent of the document writer.
    let ids = [509u32, 9, sumi_core::document::MAX_LAYER_ID];
    for (i, entry) in original
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| &e.tag == b"layr")
    {
        let id = ids[(entry.id - 2) as usize].to_le_bytes();
        let toc = 64 + i * 16 + 4;
        file[toc..toc + 4].copy_from_slice(&id);
        file[entry.offset + 4..entry.offset + 8].copy_from_slice(&id);
    }
    file[0x24..0x28].copy_from_slice(&ids[2].to_le_bytes());
    file[0x34..0x38].copy_from_slice(&ids[1].to_le_bytes());
    let mut doc = crate::load_bytes(&file).unwrap().doc;
    let next = doc.alloc_id();
    assert!(next >= 2 && !ids.contains(&next) && next <= sumi_core::document::MAX_LAYER_ID);
    let written = container::parse(&crate::save_bytes(&doc).unwrap()).unwrap();
    assert_eq!(written.layers.iter().map(|l| l.id).collect::<Vec<_>>(), ids);
    assert_eq!(
        (written.current_layer, written.active_symmetry),
        (ids[2], ids[1])
    );
}

#[test]
fn repairs_preserve_later_valid_ids_and_report_each_bad_record() {
    let names = [
        "first",
        "reserved",
        "second",
        "duplicate",
        "zero",
        "too high",
    ];
    let specs: Vec<_> = names.iter().map(|n| Spec::new(n, b"norm", 0)).collect();
    let mut file = build_file(2, 0, &specs);
    let original = container::parse(&file).unwrap();
    for ((i, e), id) in original
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| &e.tag == b"layr")
        .zip([4u32, 1, 2, 4, 0, u32::MAX])
    {
        let toc = 64 + i * 16 + 4;
        file[toc..toc + 4].copy_from_slice(&id.to_le_bytes());
        file[e.offset + 4..e.offset + 8].copy_from_slice(&id.to_le_bytes());
    }
    let loaded = crate::load_bytes(&file).unwrap();
    let ids: Vec<_> = loaded.doc.layers.iter().rev().map(|l| l.id).collect();
    assert_eq!(ids, [4, 3, 2, 5, 6, 7]);
    assert_eq!(
        loaded
            .warnings
            .iter()
            .filter(|s| s.to_string().contains("reassigned"))
            .count(),
        4
    );
    let reopened = crate::load_bytes(&crate::save_bytes(&loaded.doc).unwrap()).unwrap();
    assert!(reopened.warnings.is_empty());
    assert_eq!(
        reopened
            .doc
            .layers
            .iter()
            .rev()
            .map(|l| l.id)
            .collect::<Vec<_>>(),
        ids
    );
}

#[test]
fn saving_a_new_name_never_replaces_a_file_that_appeared_there() {
    let dir = std::env::temp_dir().join(format!("sumi-save-new-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let doc = sumi_core::Document::new(8, 8, None).unwrap();
    let path = dir.join("合稿.sai2");
    crate::save_new(&doc, &path).unwrap();
    assert!(crate::load(&path).is_ok());
    // another window got there first
    std::fs::write(&path, b"theirs").unwrap();
    let err = crate::save_new(&doc, &path).unwrap_err();
    assert!(
        matches!(&err, crate::Error::Io(e) if e.kind() == std::io::ErrorKind::AlreadyExists),
        "{err}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"theirs");
    // no temporary file is left behind; an approved overwrite still works
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    crate::save(&doc, &path).unwrap();
    assert!(crate::load(&path).is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
}
