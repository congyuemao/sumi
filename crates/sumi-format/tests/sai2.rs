//! `.sai2` through the public API: what is saved reads back the same, the
//! stored flattened image matches sumi's rendering, and damaged input gives
//! an error instead of a crash.
//!
//! The robustness cases follow GrazySAI's `crates/paint-formats/tests/robustness.rs`
//! (commit 0dece6ff075471c662c1aaf62d67ff750df37fc9), MIT License, Copyright
//! (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md.

use sumi_core::{BlendMode, Color, Document, Layer};

#[test]
fn rotated_text_and_grid_placements_survive_sai2_roundtrip() {
    use std::sync::Arc;
    use sumi_core::{
        Command, Editor,
        persgrid::PerspectiveGrid,
        text::{self, TextLayer, TextRun},
    };
    let mut doc = Document::new(160, 120, None).unwrap();
    let mut t = TextLayer::new(
        [23.25, 31.75],
        TextRun {
            text: "Sumi".into(),
            font: "Microsoft YaHei".into(),
            size: 18.25,
            color: Color::BLACK,
            bold: false,
            italic: false,
        },
    );
    t.matrix = [1., 0.125, -0.25, 0.875];
    // Include opaque header bits, a tvec tail and an unknown record.
    let mut raw = text::to_bytes(&t);
    raw[21] = 0xa7;
    raw[28..32].copy_from_slice(&35u32.to_le_bytes());
    raw.splice(64..64, [0x91, 0x82, 0x73]);
    let end = raw.len() - 4;
    raw.splice(end..end, *b"test\x03\0\0\0xyz");
    t = text::parse(&raw).unwrap();
    let mut l = layer(&mut doc, "signature");
    let text_id = l.id;
    l.tiles = text::render(&t, (160, 120));
    l.text = Some(Arc::new(t));
    doc.layers.push(l);
    let mut g = PerspectiveGrid::new(3, 160, 120);
    g.angle = 0.37;
    g.offset = [7.125, -9.75];
    g.red_finite = false;
    g.red = [3., 4.];
    g.extra = b"test\x03\0\0\0xyz".to_vec();
    let mut l = layer(&mut doc, "guide");
    let grid_id = l.id;
    l.grid = Some(Arc::new(g));
    doc.layers.push(l);
    let mut ed = Editor::new(doc);
    ed.apply(Command::RotateCanvas90 { clockwise: true })
        .unwrap();
    let expected = ed.document();
    let actual = sumi_format::load_bytes(&sumi_format::save_bytes(expected).unwrap())
        .unwrap()
        .doc;
    let want = expected.layer(text_id).unwrap().text.as_ref().unwrap();
    let reloaded = actual.layer(text_id).unwrap();
    let got = reloaded.text.as_ref().unwrap();
    assert_eq!(want.extra, raw, "placement edits retain the original block");
    assert_eq!(got.origin, want.origin);
    assert_eq!(got.matrix, want.matrix);
    assert_eq!(got.runs, want.runs);
    assert_eq!(got.extra[21], 0xa7);
    assert_eq!(&got.extra[64..67], &[0x91, 0x82, 0x73]);
    assert!(got.extra.windows(11).any(|w| w == b"test\x03\0\0\0xyz"));
    assert_eq!(
        actual.layer(grid_id).unwrap().grid,
        expected.layer(grid_id).unwrap().grid
    );
}

#[test]
fn pressure_edit_preserves_native_node_and_knot_records_through_sai2() {
    use std::sync::Arc;
    use sumi_core::linework::{
        PenCurve, PenNode, PenStyle, PressureChange, PressureChannel, PressureEdit, PressurePoint,
    };
    use sumi_core::{Command, Editor, Outcome};
    let mut ed = Editor::new(Document::new(120, 96, None).unwrap());
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddPenLayer {
            name: None,
            above: None,
            parent: None,
        })
        .unwrap()
    else {
        panic!("missing pen layer")
    };
    let Outcome::PathAdded { path, .. } = ed
        .apply(Command::PenPath {
            layer,
            nodes: vec![PenNode::at(10.0, 35.0), PenNode::at(100.0, 35.0)],
            closed: false,
            style: PenStyle {
                min_density: 0.0,
                ..PenStyle::default()
            },
            curve: PenCurve::Normal,
            symmetry: None,
        })
        .unwrap()
    else {
        panic!("missing path")
    };
    let mut doc = ed.document().clone();
    let lw = Arc::make_mut(doc.layer_mut(layer).unwrap().linework.as_mut().unwrap());
    let p = &mut lw.shapes[0].paths[0];
    p.rest = [0xfe, 0x72];
    let n = &mut p.points[0];
    n.rest = [0x82, 0x43, 0x51];
    n.second = 0.3;
    n.pressure.push(PressurePoint {
        id: 19,
        pos: 0.4,
        weight: 2.1,
        second: 0.2,
        rest: [7, 6, 5, 4],
    });
    let node = n.id;
    let mut ed = Editor::new(doc);
    for edit in [
        PressureEdit::Insert { at: 0.25 },
        PressureEdit::Move { point: 19, at: 0.7 },
        PressureEdit::Set {
            point: Some(19),
            channel: PressureChannel::Density,
            value: 0.6,
        },
    ] {
        ed.apply(Command::EditPenPressure {
            layer,
            changes: vec![PressureChange { path, node, edit }],
        })
        .unwrap();
    }
    let expected = ed
        .document()
        .layer(layer)
        .unwrap()
        .linework
        .as_ref()
        .unwrap();
    let loaded = sumi_format::load_bytes(&sumi_format::save_bytes(ed.document()).unwrap()).unwrap();
    let got = loaded.doc.layer(layer).unwrap().linework.as_ref().unwrap();
    assert_eq!(got.to_file(), expected.to_file());
    let n = &got.shapes[0].paths[0].points[0];
    assert_eq!(n.rest, [0x82, 0x43, 0x51]);
    assert_eq!(n.second, 0.3);
    assert_eq!(got.shapes[0].paths[0].rest, [0xfe, 0x72]);
    let mark = &n.pressure[1];
    assert_eq!(
        (mark.id, mark.pos, mark.weight, mark.second, mark.rest),
        (19, 0.7, 2.1, 0.6, [7, 6, 5, 4])
    );
}

#[test]
fn edited_vector_geometry_survives_native_file_roundtrip() {
    use sumi_core::linework::{
        PenCurve, PenNode, PenStyle, Style,
        geometry::{GeometryEdit, NodeRef},
        model::RawProp,
    };
    use sumi_core::{Command, Editor, Outcome};
    let mut ed = Editor::new(Document::new(128, 96, None).unwrap());
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddPenLayer {
            name: None,
            parent: None,
            above: None,
        })
        .unwrap()
    else {
        panic!("missing layer")
    };
    let Outcome::PathAdded { path, .. } = ed
        .apply(Command::PenPath {
            layer,
            nodes: vec![PenNode::at(10.0, 10.0), PenNode::at(110.0, 10.0)],
            closed: false,
            style: PenStyle::default(),
            curve: PenCurve::Normal,
            symmetry: None,
        })
        .unwrap()
    else {
        panic!("missing path")
    };
    let mut doc = ed.document().clone();
    let w = std::sync::Arc::make_mut(doc.layer_mut(layer).unwrap().linework.as_mut().unwrap());
    let shape = &mut w.shapes[0];
    let Style::Ink(ink) = &mut shape.style else {
        panic!("missing ink style")
    };
    ink.extra.push(RawProp {
        tag: *b"test",
        body: vec![0x80, 4, 3, 2],
    });
    shape.paths[0].rest = [0x7c, 0x90];
    shape.paths[0].points[1].rest = [0, 0xff, 0x82];
    shape.paths[0].points[1].second = 0.63;
    let mut ed = Editor::new(doc);
    let Outcome::PathAdded { path: copy, .. } = ed
        .apply(Command::EditPenGeometry {
            layer,
            edit: GeometryEdit::Duplicate {
                path,
                delta: [0.25, 50.0],
            },
        })
        .unwrap()
    else {
        panic!("missing duplicate")
    };
    ed.apply(Command::EditPenGeometry {
        layer,
        edit: GeometryEdit::DeformAnchor {
            target: NodeRef {
                path: copy,
                node: 1,
            },
        },
    })
    .unwrap();
    let native = sumi_format::save_bytes(ed.document()).unwrap();
    let loaded = sumi_format::load_bytes(&native).unwrap().doc;
    let actual = loaded.layer(layer).unwrap().linework.as_ref().unwrap();
    assert_eq!(
        actual.to_file(),
        ed.document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .to_file()
    );
    let (s, p) = actual.find_path(copy).unwrap();
    assert_eq!(actual.shapes[s].paths[p].points[1].rest, [1, 0xff, 0x82]);
    assert_eq!(actual.shapes[s].paths[p].points[1].second, 0.63);
}

/// A pixel as the file can store it exactly: integers over 16384, color
/// premultiplied (at most alpha).
fn px(r: u16, g: u16, b: u16, a: u16) -> [f32; 4] {
    let f = |v: u16| f32::from(v.min(a)) / 16384.0;
    [f(r), f(g), f(b), f32::from(a) / 16384.0]
}

fn layer(doc: &mut Document, name: &str) -> Layer {
    Layer::new(doc.alloc_id(), name)
}

/// 300×200: crosses the 256 px tile edge; layers with different blend modes,
/// opacity, a hidden one, a clipping one, uniform 32 px blocks, gradients and
/// semi-transparent pixels on every tile and block edge.
fn sample(background: Option<Color>) -> Document {
    let mut doc = Document::new(300, 200, background).unwrap();
    doc.layers[0].props.name = "Paper texture".into();
    for y in 0..200 {
        for x in 0..300 {
            if (x + y) % 3 != 0 {
                let a = ((x * 53 + y * 31) % 16385) as u16;
                doc.layers[0].set_pixel(
                    x,
                    y,
                    px((x * 97 % 16385) as u16, (y * 81) as u16, 9000, a),
                );
            }
        }
    }
    let mut mult = layer(&mut doc, "Multiply 57%");
    mult.props.blend = BlendMode::Multiply;
    mult.props.opacity = 0.57;
    // a uniform 32×32 block (written as one color) and pixels on tile edges
    for y in 32..64 {
        for x in 64..96 {
            mult.set_pixel(x, y, px(1000, 2000, 3000, 8192));
        }
    }
    for y in 0..200 {
        for x in [0, 31, 32, 255, 256, 288, 299] {
            mult.set_pixel(x, y, px(16384, (y * 50) as u16, 1, 16384));
        }
    }
    for x in 0..300 {
        for y in [0, 199] {
            mult.set_pixel(x, y, px(5, 6, 7, 1));
        }
    }
    doc.layers.push(mult);
    let mut hidden = layer(&mut doc, "Hidden screen");
    hidden.props.visible = false;
    hidden.props.blend = BlendMode::Screen;
    hidden.set_pixel(150, 100, px(16384, 16384, 16384, 16384));
    doc.layers.push(hidden);
    let mut clip = layer(&mut doc, "Clipped shade");
    clip.props.clipping = true;
    clip.props.blend = BlendMode::Shade;
    clip.props.opacity = 0.3;
    for y in 90..140 {
        for x in 200..290 {
            clip.set_pixel(x, y, px((x * 40) as u16, 100, (y * 60) as u16, 12000));
        }
    }
    doc.layers.push(clip);
    let mut unicode = layer(&mut doc, "線画 ✏️ Shine");
    unicode.props.blend = BlendMode::Shine;
    unicode.props.opacity = 0.0;
    doc.layers.push(unicode);
    let mut empty = layer(&mut doc, "");
    empty.props.blend = BlendMode::Divide;
    doc.layers.push(empty);
    doc
}

fn assert_same(a: &Document, b: &Document) {
    assert_eq!(
        (a.width, a.height, a.background),
        (b.width, b.height, b.background)
    );
    assert_eq!(a.layers.len(), b.layers.len());
    for (la, lb) in a.layers.iter().zip(&b.layers) {
        assert_eq!(la.props, lb.props);
        for y in 0..a.height as i32 {
            for x in 0..a.width as i32 {
                assert_eq!(
                    la.pixel(x, y),
                    lb.pixel(x, y),
                    "layer {:?} at ({x},{y})",
                    la.props.name
                );
            }
        }
        let mut ka: Vec<_> = la.tiles.keys().collect();
        let mut kb: Vec<_> = lb.tiles.keys().collect();
        ka.sort();
        kb.sort();
        assert_eq!(ka, kb, "tiles of {:?}", la.props.name);
    }
}

#[test]
fn saved_document_reads_back_identically() {
    for bg in [
        None,
        Some(Color::WHITE),
        Some(Color::BLACK),
        Some(Color([12, 200, 99])),
    ] {
        let doc = sample(bg);
        let bytes = sumi_format::save_bytes(&doc).unwrap();
        let back = sumi_format::load_bytes(&bytes).unwrap();
        assert!(back.warnings.is_empty(), "{:?}", back.warnings);
        assert_same(&doc, &back.doc);
        // file → sumi → file is lossless: saving again gives the same bytes
        assert_eq!(sumi_format::save_bytes(&back.doc).unwrap(), bytes);
    }
}

#[test]
fn save_and_load_go_through_files() {
    let doc = sample(Some(Color::WHITE));
    let dir = std::env::temp_dir().join(format!("sumi-format-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.sai2");
    sumi_format::save(&doc, &path).unwrap();
    sumi_format::save(&doc, &path).unwrap(); // over an existing file
    let back = sumi_format::load(&path).unwrap();
    assert_same(&doc, &back.doc);
    assert!(!dir.join("t.sai2.tmp").exists());
    std::fs::remove_dir_all(&dir).ok();
    assert!(matches!(
        sumi_format::load(&path),
        Err(sumi_format::Error::Io(_))
    ));
}

#[test]
fn arbitrary_float_pixels_round_to_the_nearest_file_value() {
    let mut doc = Document::new(40, 40, None).unwrap();
    let p = [0.123_456, 0.5, 0.000_01, 0.7];
    doc.layers[0].set_pixel(1, 1, p);
    let back = sumi_format::load_bytes(&sumi_format::save_bytes(&doc).unwrap()).unwrap();
    let q = back.doc.layers[0].pixel(1, 1);
    for c in 0..4 {
        assert!((p[c] - q[c]).abs() <= 0.5 / 16384.0, "{p:?} {q:?}");
    }
}

#[test]
fn stored_flattened_image_matches_the_render() {
    for bg in [None, Some(Color::WHITE), Some(Color([12, 200, 99]))] {
        let doc = sample(bg);
        let bytes = sumi_format::save_bytes(&doc).unwrap();
        let (w, h, rgba) = sumi_format::read_flattened(&bytes).unwrap();
        assert_eq!((w, h), (300, 200));
        assert_eq!(rgba, doc.render_rgba8());
    }
}

/// Deterministic generator (xorshift): the same cases on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Reading must give a document or an error, never a panic; whatever is
/// read must be within sumi's limits.
fn read_all(bytes: &[u8]) {
    if let Ok(l) = sumi_format::load_bytes(bytes) {
        assert!(l.doc.width <= sumi_core::document::MAX_SIDE);
        assert!(!l.doc.layers.is_empty());
    }
    let _ = sumi_format::read_flattened(bytes);
}

#[test]
fn damaged_files_give_errors_not_panics() {
    let mut doc = sample(None);
    doc.layers.truncate(3);
    let orig = sumi_format::save_bytes(&doc).unwrap();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ orig.len() as u64);
    // truncated files: every one of these is an error
    for k in 0..48 {
        let at = orig.len() * k / 48;
        assert!(sumi_format::load_bytes(&orig[..at]).is_err(), "cut at {at}");
    }
    // flipped bits
    for _ in 0..300 {
        let mut b = orig.clone();
        let i = rng.below(b.len());
        b[i] ^= 1 << rng.below(8);
        read_all(&b);
    }
    // damaged 4-byte fields, in both byte orders
    for _ in 0..200 {
        let mut b = orig.clone();
        let i = rng.below(b.len() - 4);
        let v: u32 = [0, 0x7FFF_FFFF, 0xFFFF_FFFF, 0x8000_0000][rng.below(4)];
        b[i..i + 4].copy_from_slice(&v.to_le_bytes());
        if rng.below(2) == 0 {
            b[i..i + 4].reverse();
        }
        read_all(&b);
    }
}

#[test]
fn damaged_table_entries_give_errors() {
    let doc = sample(None);
    let orig = sumi_format::save_bytes(&doc).unwrap();
    let count = u32::from_le_bytes(orig[0x20..0x24].try_into().unwrap()) as usize;
    let set_u32 =
        |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let set_u64 =
        |b: &mut Vec<u8>, at: usize, v: u64| b[at..at + 8].copy_from_slice(&v.to_le_bytes());
    // entry count larger than the file can hold
    for v in [u32::MAX, 100_001, (orig.len() / 16) as u32] {
        let mut b = orig.clone();
        set_u32(&mut b, 0x20, v);
        assert!(sumi_format::load_bytes(&b).is_err(), "count {v}");
    }
    // every entry pointing past the end of the file
    for e in 0..count {
        let mut b = orig.clone();
        set_u64(&mut b, 64 + e * 16 + 8, orig.len() as u64);
        assert!(sumi_format::load_bytes(&b).is_err(), "entry {e}");
        let mut b = orig.clone();
        set_u64(&mut b, 64 + e * 16 + 8, u64::MAX);
        assert!(sumi_format::load_bytes(&b).is_err(), "entry {e}");
    }
    // entries pointing into the header, into each other, with wrong tags or ids
    let mut rng = Rng(42);
    for _ in 0..300 {
        let mut b = orig.clone();
        let e = rng.below(count);
        match rng.below(3) {
            0 => set_u64(&mut b, 64 + e * 16 + 8, rng.below(orig.len()) as u64),
            1 => set_u32(&mut b, 64 + e * 16 + 4, rng.below(12) as u32),
            _ => b[64 + e * 16..64 + e * 16 + 4]
                .copy_from_slice([b"layr", b"lpix", b"intg", b"mpix"][rng.below(4)]),
        }
        read_all(&b);
    }
    // a bad signature, a bad size, a canvas too large for sumi
    let mut b = orig.clone();
    b[0] = b'X';
    assert!(matches!(
        sumi_format::load_bytes(&b),
        Err(sumi_format::Error::Malformed(_))
    ));
    for (w, h) in [(0, 10), (10, 0), (100_001, 10)] {
        let mut b = orig.clone();
        set_u32(&mut b, 0x14, w);
        set_u32(&mut b, 0x18, h);
        assert!(
            matches!(
                sumi_format::load_bytes(&b),
                Err(sumi_format::Error::Malformed(_))
            ),
            "{w}x{h}"
        );
    }
    let mut b = orig;
    set_u32(&mut b, 0x14, 50_000);
    set_u32(&mut b, 0x18, 50_000);
    let doc = sumi_format::load_bytes(&b).unwrap().doc;
    assert_eq!((doc.width, doc.height), (50_000, 50_000));
    assert!(matches!(
        sumi_format::read_flattened(&b),
        Err(sumi_format::Error::Notice(sumi_core::Notice::OutOfMemory(
            _
        )))
    ));
}

#[test]
fn random_bytes_give_errors() {
    let mut rng = Rng(7);
    for n in 0..200 {
        let len = rng.below(4096);
        let mut b: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        assert!(sumi_format::load_bytes(&b).is_err());
        // with a valid signature and a plausible header, the rest random
        if b.len() >= 64 {
            b[..16].copy_from_slice(b"SAI-CANVAS-TYPE0");
            b[0x14..0x18].copy_from_slice(&(1 + n as u32).to_le_bytes());
            b[0x18..0x1c].copy_from_slice(&(1 + n as u32).to_le_bytes());
            b[0x20..0x24].copy_from_slice(&((len as u32 - 64) / 16 / 2).to_le_bytes());
            read_all(&b);
        }
    }
}

#[test]
fn layer_handles_survive_a_gap_and_undo() {
    use serde_json::json;
    use std::collections::BTreeMap;
    use sumi_core::{Command, Editor, Outcome};
    let mut editor = Editor::new(Document::new(32, 32, None).unwrap());
    let add = |ed: &mut Editor, value| {
        let cmd: Command = serde_json::from_value(value).unwrap();
        let Outcome::LayerAdded { layer } = ed.apply(cmd).unwrap() else {
            panic!("expected layer")
        };
        layer
    };
    let folder = add(&mut editor, json!({"op":"add_folder","name":"Folder"}));
    editor
        .apply(serde_json::from_value(json!({"op":"add_mask","layer":folder})).unwrap())
        .unwrap();
    let middle = add(
        &mut editor,
        json!({"op":"add_layer","name":"Middle","parent":folder}),
    );
    add(
        &mut editor,
        json!({"op":"add_text_layer","name":"Text","parent":folder,"x":1,"y":1,"text":"A"}),
    );
    add(
        &mut editor,
        json!({"op":"add_pen_layer","name":"Pen","parent":folder}),
    );
    add(
        &mut editor,
        json!({"op":"add_grid_layer","name":"Grid","points":2}),
    );
    let ids = |doc: &Document| {
        doc.layer_infos()
            .into_iter()
            .map(|l| (l.name, (l.id, l.parent)))
            .collect::<BTreeMap<_, _>>()
    };
    let original = ids(editor.document());
    for deleted in [false, true] {
        if deleted {
            editor
                .apply(Command::DeleteLayer { layer: middle })
                .unwrap();
        }
        let bytes = sumi_format::save_bytes(editor.document()).unwrap();
        let loaded = sumi_format::load_bytes(&bytes).unwrap();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let mut expected = original.clone();
        if deleted {
            expected.remove("Middle");
        }
        assert_eq!(ids(&loaded.doc), expected);
        assert!(loaded.doc.layer(folder).unwrap().mask.is_some());
    }
    editor.undo().unwrap();
    assert_eq!(ids(editor.document()), original);
}
