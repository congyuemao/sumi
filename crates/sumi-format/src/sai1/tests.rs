use super::*;

// FourCCs are numeric big-endian constants stored as little-endian DWORDs.
fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    out.extend(u32::from_be_bytes(*tag).to_le_bytes());
    out.extend((payload.len() as u32).to_le_bytes());
    out.extend(payload);
}

fn layer(kind: u32, id: u32, bounds: [i32; 4], blend: &[u8; 4], name: &str) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend(kind.to_le_bytes());
    data.extend(id.to_le_bytes());
    for value in bounds {
        data.extend(value.to_le_bytes());
    }
    data.extend(0u32.to_le_bytes());
    data.extend([100, 1, 0, 0, 0]);
    data.extend(u32::from_be_bytes(*blend).to_le_bytes());
    let mut field = [0; 256];
    field[..name.len()].copy_from_slice(name.as_bytes());
    chunk(&mut data, b"name", &field);
    data
}

fn solid_planes(out: &mut Vec<u8>, values: &[u8]) {
    for &value in values {
        out.extend(16u16.to_le_bytes());
        for _ in 0..8 {
            out.extend([0x81, value]);
        }
    }
}

fn fixture() -> Vec<u8> {
    encode(&fixture_files())
}

fn encode(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let files: Vec<_> = files.iter().map(|(p, d)| (*p, d.as_slice())).collect();
    archive::encode_fixture(&files)
}

// Two painted tiles; an attached mask reveals only the one at x = 32.
fn fixture_files() -> Vec<(&'static str, Vec<u8>)> {
    let mut canvas = Vec::new();
    for n in [0x10u32, 80, 64] {
        canvas.extend(n.to_le_bytes());
    }
    chunk(&mut canvas, b"layr", &7u32.to_le_bytes());
    chunk(&mut canvas, b"zzzz", &[0xaa, 0xbb, 0xcc]);
    canvas.extend([0; 4]);

    let mut table = Vec::from(2u32.to_le_bytes());
    for id in [7u32, 8] {
        table.extend(id.to_le_bytes());
        table.extend(0u16.to_le_bytes());
        table.extend(1u16.to_le_bytes());
    }
    let mut folder = layer(8, 7, [8, 8, 0, 0], b"pass", "Group");
    folder.extend([0; 4]);
    let mut ink = layer(3, 8, [8, 8, 64, 32], b"norm", "Ink");
    chunk(&mut ink, b"pfid", &7u32.to_le_bytes());
    ink.extend([0; 4]);
    ink.extend([1, 1]);
    for _ in 0..2 {
        solid_planes(&mut ink, &[0, 0, 255, 255, 0, 0, 255, 255]);
    }
    let mut subtable = Vec::from(1u32.to_le_bytes());
    subtable.extend(9u32.to_le_bytes());
    subtable.extend([0, 0, 1, 0]);
    let mut mask = layer(6, 9, [40, 8, 32, 32], b"norm", "Reveal");
    chunk(&mut mask, b"plid", &8u32.to_le_bytes());
    chunk(&mut mask, b"lmfl", &3u32.to_le_bytes());
    mask.extend([0; 4]);
    mask.push(1);
    solid_planes(&mut mask, &[0, 0x40]);
    vec![
        ("/canvas", canvas),
        ("/laytbl", table),
        ("/layers/00000007", folder),
        ("/layers/00000008", ink),
        ("/subtbl", subtable),
        ("/sublayers/00000009", mask),
        ("/future", vec![1, 2, 3]),
    ]
}

fn assert_picture(doc: &sumi_core::Document) {
    assert_eq!((doc.width, doc.height), (80, 64));
    assert_eq!(doc.layers.len(), 1);
    let group = &doc.layers[0];
    assert_eq!(group.props.name, "Group");
    assert!(group.props.pass_through);
    let children = group.children.as_ref().unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].props.name, "Ink");
    let mask = children[0].mask.as_ref().unwrap();
    assert!(mask.enabled);
    assert_eq!(mask.value(31, 0), 1.0);
    assert_eq!(mask.value(32, 0), 0.0);
    let rgba = doc.render_rgba8();
    let at = |x: usize, y: usize| &rgba[(y * 80 + x) * 4..(y * 80 + x) * 4 + 4];
    assert_eq!(at(31, 0), [255; 4]);
    assert_eq!(at(32, 0), [255, 0, 0, 255]);
    assert_eq!(at(63, 31), [255, 0, 0, 255]);
    assert_eq!(at(64, 31), [255; 4]);
}

#[test]
fn encrypted_project_import_and_save_as_sai2() {
    let bytes = fixture();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/sai1-import.sai");
    assert_eq!(
        bytes.as_slice(),
        include_bytes!("../../tests/data/sai1-import.sai")
    );
    assert_picture(&load_sai1(&path).unwrap().doc);
    let loaded = load_sai1_bytes(&bytes).unwrap();
    assert_picture(&loaded.doc);
    assert!(
        loaded
            .warnings
            .iter()
            .any(|w| w.to_string().contains("zzzz"))
    );
    assert!(
        loaded
            .warnings
            .iter()
            .any(|w| w.to_string().contains("/future"))
    );
    let saved = crate::save_bytes(&loaded.doc).unwrap();
    assert_picture(&crate::load_bytes(&saved).unwrap().doc);
}

#[test]
fn incomplete_encrypted_project_never_opens() {
    let bytes = fixture();
    for end in [0, 1, 4095, 4096, 8192, bytes.len() - 1] {
        assert!(load_sai1_bytes(&bytes[..end]).is_err(), "prefix {end}");
    }
}

#[test]
fn missing_document_files_report_their_path() {
    for (files, missing) in [
        (vec![("/laytbl", vec![0; 4])], "/canvas"),
        (
            vec![(
                "/canvas",
                [0x10u32, 5, 7, 0]
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect(),
            )],
            "/laytbl",
        ),
    ] {
        let paths: Vec<_> = files
            .iter()
            .map(|(p, data)| (*p, data.as_slice()))
            .collect();
        let error = load_sai1_bytes(&archive::encode_fixture(&paths)).unwrap_err();
        assert!(error.to_string().contains(missing), "{error}");
    }
}

#[test]
fn reports_layer_file_with_mismatched_id() {
    let canvas: Vec<_> = [16u32, 32, 32, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let table: Vec<_> = [1u32, 2, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let mut record = layer(3, 3, [8, 8, 0, 0], b"norm", "Ink");
    record.extend([0; 4]);
    let bytes = archive::encode_fixture(&[
        ("/canvas", &canvas),
        ("/laytbl", &table),
        ("/layers/00000002", &record),
    ]);
    let err = load_sai1_bytes(&bytes).unwrap_err().to_string();
    assert!(err.contains("/layers/00000002"), "{err}");
}

/// Every page is checksummed, so damage from outside rarely gets past the
/// container. Here the streams are damaged first and then packed correctly.
#[test]
fn damaged_streams_in_an_intact_container() {
    use crate::fault;
    let mut files = fixture_files();
    // A pen layer (kind 5) on top: one line, 16-byte nodes, two nodes.
    let mut pen = layer(5, 10, [8, 8, 0, 0], b"norm", "Pen");
    pen.extend([0; 4]);
    for v in [1u32, 16, 2] {
        pen.extend(v.to_le_bytes());
    }
    pen.extend([
        3, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0x80, 0x75, 0x80, 0x18, 0x80, 0x19,
        0x80, 0xff,
    ]);
    pen.extend([0; 4]);
    for (x, y) in [(10i32, 10i32), (60, 40)] {
        for v in [x << 16, y << 16, 0xffff, 0x8000] {
            pen.extend(v.to_le_bytes());
        }
    }
    pen.extend([0; 4]);
    files[1].1[0] = 3;
    files[1].1.extend([10, 0, 0, 0, 0, 0, 1, 0]);
    files.push(("/layers/0000000a", pen));
    let whole = load_sai1_bytes(&encode(&files)).unwrap();
    assert_eq!(whole.doc.walk().len(), 3);
    fault::sweep("sai1 streams", 150, |rng, what| {
        let mut files = files.clone();
        let target = rng.below(files.len());
        let layout = fault::Layout {
            fields: (0..files[target].1.len().min(520)).collect(),
            big_endian: false,
        };
        let (faults, bytes) = fault::damage(rng, &files[target].1, &layout);
        *what = format!("{}: {faults}", files[target].0);
        files[target].1 = bytes;
        if let Ok(loaded) = load_sai1_bytes(&encode(&files)) {
            let doc = &loaded.doc;
            let pixels = u64::from(doc.width) * u64::from(doc.height);
            fault::exercise(doc, pixels < 100_000 && rng.below(25) == 0);
        }
    });
}
