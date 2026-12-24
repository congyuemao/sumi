use super::*;
use std::io::Write;

fn layer(name: &str) -> PsdLayer {
    PsdLayer {
        name: name.into(),
        left: -2,
        top: 3,
        width: 3,
        height: 2,
        rgba: vec![
            0, 1, 2, 0, 30, 40, 50, 128, 255, 254, 253, 255, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
            17, 18,
        ],
        opacity: 255,
        blend: BlendMode::Normal,
        visible: true,
        clipping: false,
        locks: Locks::default(),
        mask: None,
    }
}
#[test]
fn previews_read_only_the_merged_image() {
    let image = sample();
    for big in [false, true] {
        let bytes = encode(&image, big).unwrap();
        assert_eq!(
            decode_composite(&bytes).unwrap(),
            (image.width, image.height, decode(&bytes).unwrap().composite)
        );
        assert!(decode_composite(&bytes[..bytes.len() - 1]).is_err());
    }
    assert!(decode_composite(b"8BPX").is_err());
}

fn sample() -> PsdImage {
    let a = layer("底部 😀");
    let mut b = layer("clipped");
    b.clipping = true;
    b.locks.alpha = true;
    let mut c = layer("hidden mask");
    c.visible = false;
    c.opacity = 128;
    c.blend = BlendMode::Multiply;
    c.mask = Some(PsdMask {
        left: -4,
        top: 2,
        width: 2,
        height: 3,
        data: vec![0, 255, 128, 34, 200, 19],
        default: 0,
        enabled: false,
        relative: true,
    });
    PsdImage {
        width: 4,
        height: 3,
        composite: (0..48).map(|i| (i * 17) as u8).collect(),
        background: None,
        resolution: None,
        display_units: [0; 2],
        layers: vec![
            PsdNode::Group(PsdGroup {
                name: "文件夹 🖌️".into(),
                opacity: 177,
                blend: None,
                visible: false,
                open: false,
                clipping: true,
                locks: Locks::default(),
                mask: None,
                children: vec![PsdNode::Layer(a), PsdNode::Layer(b), PsdNode::Layer(c)],
            }),
            PsdNode::Layer(layer("top")),
        ],
    }
}
#[test]
fn psd_psb_round_trip_all_fields_and_unicode() {
    for big in [false, true] {
        let image = sample();
        let bytes = encode(&image, big).unwrap();
        assert_eq!(&bytes[..6], if big { b"8BPS\0\x02" } else { b"8BPS\0\x01" });
        assert_eq!(decode(&bytes).unwrap(), image);
        let mut nested = image.clone();
        if let PsdNode::Group(g) = &mut nested.layers[0] {
            g.blend = Some(BlendMode::Multiply);
            g.open = true;
            g.children.push(PsdNode::Group(PsdGroup {
                name: "empty".into(),
                opacity: 255,
                blend: Some(BlendMode::Normal),
                visible: true,
                open: true,
                clipping: false,
                locks: Locks::default(),
                mask: None,
                children: Vec::new(),
            }));
            if let PsdNode::Layer(l) = &mut g.children[2] {
                let m = l.mask.as_mut().unwrap();
                m.enabled = true;
                m.default = 255;
            }
        }
        assert_eq!(decode(&encode(&nested, big).unwrap()).unwrap(), nested);
    }
}
#[test]
fn psd_packbits_random_runs_and_invalid_rows() {
    let mut seed = 0x12345678u32;
    for len in [0, 1, 2, 3, 127, 128, 129, 255, 256, 1000, 40000] {
        let mut row = Vec::new();
        for i in 0..len {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            row.push(if i % 600 < 300 { 7 } else { seed as u8 });
        }
        assert_eq!(unpackbits(&packbits(&row), len).unwrap(), row);
        let literals: Vec<_> = (0..len).map(|i| i as u8).collect();
        assert_eq!(unpackbits(&packbits(&literals), len).unwrap(), literals);
    }
    assert!(unpackbits(&[0], 1).is_err());
    assert!(unpackbits(&[129, 42], 127).is_err());
    assert!(unpackbits(&[0, 42], 2).is_err());
    assert_eq!(unpackbits(&[128, 0, 42, 128], 1).unwrap(), vec![42]);
}
#[test]
fn psd_malformed_truncations_and_mutations_do_not_panic() {
    for big in [false, true] {
        let bytes = encode(&sample(), big).unwrap();
        for n in 0..bytes.len() {
            assert!(
                decode(&bytes[..n]).is_err(),
                "accepted prefix {n}/{}",
                bytes.len()
            );
        }
        let mut wrong = bytes.clone();
        wrong[0] = 0;
        assert!(decode(&wrong).is_err());
        // Corrupt fields, lengths and compression controls throughout a valid file.
        for n in 0..bytes.len() {
            let mut changed = bytes.clone();
            changed[n] ^= 255;
            assert!(
                std::panic::catch_unwind(|| decode(&changed)).is_ok(),
                "panic at {n}"
            );
        }
        let mut enormous = bytes.clone();
        enormous[18..22].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode(&enormous).is_err());
    }
}
#[test]
fn psd_size_limits_and_invalid_buffers() {
    let mut image = PsdImage {
        width: 40000,
        height: 1,
        layers: vec![],
        composite: vec![42; 160000],
        background: None,
        resolution: None,
        display_units: [0; 2],
    };
    assert!(encode(&image, false).is_err());
    let back = decode(&encode(&image, true).unwrap()).unwrap();
    assert_eq!((back.width, back.height), (40000, 1));
    assert_eq!(back.composite, image.composite);
    assert_eq!(back.layers.len(), 1);
    image.width = 300001;
    assert!(encode(&image, true).is_err());
    image.width = 4;
    assert!(encode(&image, false).is_err());
    image = sample();
    if let PsdNode::Layer(l) = &mut image.layers[1] {
        l.left = i32::MAX;
    }
    assert!(encode(&image, false).is_err());
    image = sample();
    if let PsdNode::Layer(l) = &mut image.layers[1] {
        l.rgba.pop();
    }
    assert!(encode(&image, false).is_err());
}
fn zlib(raw: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(raw).unwrap();
    z.finish().unwrap()
}
/// Synthetic external-style files keep coverage independent of the encoder's record layout.
fn header(big: bool, channels: u16, depth: u16, mode: u16, w: u32, h: u32) -> Vec<u8> {
    let mut v = b"8BPS".to_vec();
    v.extend((if big { 2u16 } else { 1u16 }).to_be_bytes());
    v.extend([0; 6]);
    v.extend(channels.to_be_bytes());
    v.extend(h.to_be_bytes());
    v.extend(w.to_be_bytes());
    v.extend(depth.to_be_bytes());
    v.extend(mode.to_be_bytes());
    v.extend([0; 8]);
    v
}

#[test]
fn psd_pixel_and_composite_budgets_precede_channel_reads() {
    for big in [false, true] {
        assert!(
            decode(&header(big, 4, 8, 3, 16385, 16384))
                .unwrap_err()
                .to_string()
                .contains("268435456")
        );
        // A 30-byte file cannot claim a 16384 × 16384 composite; the
        // same header backed by enough data gets past the budget.
        let small = header(big, 4, 8, 3, 16384, 16384);
        assert!(decode(&small).unwrap_err().to_string().contains("budget"));
        let mut padded = small.clone();
        padded.resize(small.len() + (1 << 20), 0);
        let err = decode(&padded).unwrap_err();
        assert!(!err.to_string().contains("budget"), "{err}");
        let err = decode(&header(big, 4, 8, 3, 8192, 8192)).unwrap_err();
        assert!(err.to_string().contains("truncated"), "{err}");
        assert!(
            decode(&header(big, 56, 16, 3, 8192, 8192))
                .unwrap_err()
                .to_string()
                .contains("2 GiB")
        );
    }
    let mut budget = DecodeBudget(BASE_DECODED_BYTES);
    budget.charge(BASE_DECODED_BYTES).unwrap();
    assert!(budget.charge(1).is_err());
}

#[test]
fn psd_aggregate_layers_and_masks_are_budgeted_before_inflation() {
    for big in [false, true] {
        let (mut record, _) = external_record(0, 16, big);
        for (chunk, value) in record[..16]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip([0i32, 0, 8192, 8192])
        {
            chunk.copy_from_slice(&value.to_be_bytes());
        }
        // There are deliberately no channel bytes. All layer rectangles
        // must be budgeted before the first missing channel is read.
        let mut info = 4u16.to_be_bytes().to_vec();
        for _ in 0..4 {
            info.extend(&record);
        }
        let err = read_layers(
            Reader { d: &info },
            16,
            true,
            big,
            false,
            &mut DecodeBudget(BASE_DECODED_BYTES),
        )
        .unwrap_err();
        assert!(err.to_string().contains("2 GiB"), "{err}");

        let (mut record, _) = external_record(0, 16, big);
        let extra = 16 + 2 + 3 * (2 + if big { 8 } else { 4 }) + 12 + 4;
        for (chunk, value) in record[extra + 4..extra + 20]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip([0i32, 0, 30_000, 30_000])
        {
            chunk.copy_from_slice(&value.to_be_bytes());
        }
        let mut info = 1u16.to_be_bytes().to_vec();
        info.extend(record);
        let err = read_layers(
            Reader { d: &info },
            16,
            true,
            big,
            false,
            &mut DecodeBudget(BASE_DECODED_BYTES),
        )
        .unwrap_err();
        assert!(err.to_string().contains("2 GiB"), "{err}");
    }
}
fn compressed(raw: &[u8], comp: u16, depth: u16, row_bytes: usize, big: bool) -> Vec<u8> {
    let mut v = comp.to_be_bytes().to_vec();
    match comp {
        0 => v.extend(raw),
        1 => {
            let rows: Vec<_> = raw.chunks(row_bytes).map(packbits).collect();
            for row in &rows {
                if big {
                    v.extend((row.len() as u32).to_be_bytes());
                } else {
                    v.extend((row.len() as u16).to_be_bytes());
                }
            }
            for row in rows {
                v.extend(row);
            }
        }
        2 => v.extend(zlib(raw)),
        3 => {
            let mut delta = Vec::new();
            for row in raw.chunks(row_bytes) {
                if depth == 16 {
                    let mut prev = 0u16;
                    for c in row.as_chunks::<2>().0.iter() {
                        let n = u16::from_be_bytes([c[0], c[1]]);
                        delta.extend(n.wrapping_sub(prev).to_be_bytes());
                        prev = n;
                    }
                } else {
                    let mut prev = 0u8;
                    for &n in row {
                        delta.push(n.wrapping_sub(prev));
                        prev = n;
                    }
                }
            }
            v.extend(zlib(&delta));
        }
        _ => unreachable!(),
    }
    v
}
#[test]
fn psd_flat_rgb_grayscale_raw_rle_zip_and_prediction_8_16() {
    for big in [false, true] {
        for gray in [false, true] {
            for depth in [8, 16] {
                for comp in 0..=3 {
                    let channels = if gray { 2 } else { 4 };
                    let values: Vec<u16> = (0..channels * 6)
                        .map(|i| [0, 128, 129, 32768, 65406, 65535][i % 6])
                        .collect();
                    let raw: Vec<_> = if depth == 8 {
                        values.iter().map(|n| (n / 257) as u8).collect()
                    } else {
                        values.iter().flat_map(|n| n.to_be_bytes()).collect()
                    };
                    let mut file =
                        header(big, channels as u16, depth, if gray { 1 } else { 3 }, 3, 2);
                    put_len(&mut file, 0, big).unwrap();
                    file.extend(compressed(&raw, comp, depth, 3 * depth as usize / 8, big));
                    let got = decode(&file).unwrap();
                    let want_samples = samples(&raw, depth);
                    let mut want = Vec::new();
                    for i in 0..6 {
                        for c in 0..3 {
                            want.push(want_samples[if gray { i } else { c * 6 + i }]);
                        }
                        want.push(want_samples[(channels - 1) * 6 + i]);
                    }
                    assert_eq!(got.composite, want, "{big} {gray} {depth} {comp}");
                    assert_eq!(decode_composite(&file).unwrap().2, want);
                    let PsdNode::Layer(l) = &got.layers[0] else {
                        panic!("expected flattened layer")
                    };
                    assert_eq!(l.rgba, want);
                    assert_eq!(l.width, 3);
                    assert_eq!(l.height, 2);
                }
            }
        }
    }
    assert_eq!(
        samples(&[0, 128, 0, 129, 255, 126, 255, 127], 16),
        [0, 1, 254, 255]
    );
}
#[test]
fn psd_blend_table_prefers_photoshop_modes() {
    for m in BlendMode::MENU {
        let expected = match m {
            BlendMode::Shine => BlendMode::LinearDodge,
            BlendMode::Shade => BlendMode::LinearBurn,
            BlendMode::ShadeShine => BlendMode::LinearLight,
            BlendMode::Burn => BlendMode::ColorBurn,
            BlendMode::Dodge => BlendMode::ColorDodge,
            BlendMode::BurnDodge => BlendMode::VividLight,
            BlendMode::HardMix => BlendMode::TsHardMix,
            BlendMode::Difference => BlendMode::TsDifference,
            _ => m,
        };
        assert_eq!(mode_of(psd_key(m)), expected);
    }
    assert_eq!(mode_of(b"????"), BlendMode::Normal);
    assert_eq!(legacy_name(&[0x80, 0xe9, 0x97]), "€é—");
}

fn external_record(section: u32, depth: u16, big: bool) -> (Vec<u8>, Vec<u8>) {
    let is_layer = section == 0;
    let mut record = Vec::new();
    for v in if is_layer { [-1i32, 2, 0, 4] } else { [0; 4] } {
        record.extend(v.to_be_bytes());
    }
    let mut pixels = Vec::new();
    let mut channels = Vec::new();
    if is_layer {
        for (id, values) in [
            (0i16, [129u16, 65406]),
            (-1, [65535, 32768]),
            (-2, [0, 65535]),
        ] {
            let raw: Vec<_> = if depth == 16 {
                values.iter().flat_map(|n| n.to_be_bytes()).collect()
            } else {
                values.iter().map(|n| (n / 257) as u8).collect()
            };
            let data = compressed(&raw, 3, depth, 2 * depth as usize / 8, big);
            channels.push((id, data.len()));
            pixels.extend(data);
        }
    }
    record.extend((channels.len() as u16).to_be_bytes());
    for (id, len) in channels {
        record.extend(id.to_be_bytes());
        put_len(&mut record, len, big).unwrap();
    }
    record.extend(b"8BIM");
    record.extend(b"????");
    record.extend([128, 1, 3, 0]);
    let mut extra = Vec::new();
    if is_layer {
        extra.extend(20u32.to_be_bytes());
        for v in [0i32, 0, 1, 2] {
            extra.extend(v.to_be_bytes());
        }
        extra.extend([255, 3, 0, 0]); // "Relative" flag (ignored, as SAI), disabled mask.
    } else {
        extra.extend(0u32.to_be_bytes());
    }
    extra.extend(0u32.to_be_bytes());
    extra.extend([1, 0xe9, 0, 0]);
    // Odd unknown block length exercises external padding, not our block writer.
    extra.extend(b"8BIMzzzz");
    extra.extend(1u32.to_be_bytes());
    extra.extend([42, 0]);
    if section != 0 {
        extra.extend(b"8BIMlsct");
        extra.extend(12u32.to_be_bytes());
        extra.extend(section.to_be_bytes());
        extra.extend(b"8BIMmul ");
    }
    record.extend((extra.len() as u32).to_be_bytes());
    record.extend(extra);
    (record, pixels)
}
#[test]
fn parallel_layer_decoding_matches_serial_results_and_first_error() {
    for big in [false, true] {
        for depth in [8, 16] {
            let (record, pixels) = external_record(0, depth, big);
            let (close, _) = external_record(2, depth, big);
            let check = |records: [&[u8]; 3], bytes: &[u8]| {
                let mut info = 3u16.to_be_bytes().to_vec();
                for rec in records {
                    info.extend_from_slice(rec);
                }
                info.extend_from_slice(bytes);
                let run = |threshold| {
                    let mut budget = DecodeBudget(BASE_DECODED_BYTES);
                    let result = read::read_layers_with(
                        Reader { d: &info },
                        depth,
                        true,
                        big,
                        false,
                        &mut budget,
                        threshold,
                    )
                    .map_err(|err| err.to_string());
                    (result, budget.0)
                };
                let old = run(usize::MAX);
                let new = run(0);
                assert_eq!(old, new);
                new.0
            };
            let normal = [&record[..]; 3];
            let mut data = pixels.repeat(3);
            assert_eq!(check(normal, &data).unwrap().0.len(), 3);
            // A broken first compression word wins even if later lengths
            // run off the section. An earlier invalid folder wins over both.
            data[..2].copy_from_slice(&99u16.to_be_bytes());
            data.truncate(pixels.len() + 1);
            assert!(check(normal, &data).unwrap_err().contains("compression 99"));
            assert!(
                check([&close, &record, &record], &data)
                    .unwrap_err()
                    .contains("group without")
            );
        }
    }
}

#[test]
fn psd_external_style_groups_masks_latin_names_and_lr16() {
    for big in [false, true] {
        for depth in [8, 16] {
            let mut records = Vec::new();
            let mut pixels = Vec::new();
            for section in [3, 0, 2] {
                let (r, p) = external_record(section, depth, big);
                records.extend(r);
                pixels.extend(p);
            }
            let mut info = (-3i16).to_be_bytes().to_vec();
            info.extend(records);
            info.extend(pixels);
            if !info.len().is_multiple_of(2) {
                info.push(0);
            }
            let mut lm = Vec::new();
            if depth == 16 {
                put_len(&mut lm, 0, big).unwrap();
                lm.extend(0u32.to_be_bytes());
                lm.extend(b"8BIMzzzz");
                lm.extend(1u32.to_be_bytes());
                lm.extend([42, 0, 0, 0]);
                lm.extend(b"8BIMLr16");
                put_len(&mut lm, info.len(), big).unwrap();
                lm.extend(info);
            } else {
                put_len(&mut lm, info.len(), big).unwrap();
                lm.extend(info);
                lm.extend(0u32.to_be_bytes());
            }
            let mut file = header(big, 1, depth, 1, 2, 1);
            put_len(&mut file, lm.len(), big).unwrap();
            file.extend(lm);
            let raw = if depth == 16 {
                vec![0, 129, 255, 126]
            } else {
                vec![3, 252]
            };
            file.extend(compressed(&raw, 0, depth, raw.len(), big));
            let got = decode(&file).unwrap();
            let PsdNode::Group(g) = &got.layers[0] else {
                panic!("expected group")
            };
            assert_eq!(g.name, "é");
            assert!(!g.open);
            assert_eq!(g.blend, Some(BlendMode::Multiply));
            let PsdNode::Layer(l) = &g.children[0] else {
                panic!("expected layer")
            };
            assert_eq!((l.left, l.top, l.width, l.height), (2, -1, 2, 1));
            assert_eq!(l.blend, BlendMode::Normal);
            assert!(l.clipping && l.locks.alpha && !l.visible);
            assert_eq!(
                l.rgba,
                if depth == 16 {
                    vec![1, 1, 1, 255, 254, 254, 254, 128]
                } else {
                    vec![0, 0, 0, 255, 254, 254, 254, 127]
                }
            );
            let m = l.mask.as_ref().unwrap();
            assert_eq!((m.left, m.top, m.width, m.height), (0, 0, 2, 1));
            assert_eq!(m.data, [0, 255]);
            assert!(!m.enabled && m.relative);
            assert_eq!(m.default, 255);
        }
    }
}
#[test]
fn psd_rejects_bad_compression_and_lengths() {
    assert!(read_channel(&[], 1, 1, 8, false).is_err());
    assert!(read_channel(&[0, 0, 1], 2, 1, 8, false).is_err());
    assert!(read_channel(&[0, 9], 0, 0, 8, false).is_err());
    let zip = zlib(&[1, 2, 3]);
    assert!(unpack(2, &zip, &[], 1, 2, 8).is_err());
    assert!(unpack(2, &zip, &[], 1, 4, 8).is_err());
    assert!(unpack(2, &zip[..zip.len() - 1], &[], 1, 3, 8).is_err());
    let mut r = Reader { d: &[255; 8] };
    assert!(r.section(true).is_err());
    assert!(rect_size([i32::MIN, i32::MIN, i32::MAX, i32::MAX], true).is_err());
}
#[test]
fn psd_rejects_unbalanced_and_excessively_nested_groups() {
    let mut image = sample();
    let mut bytes = encode(&image, false).unwrap();
    let pos = bytes.windows(4).position(|w| w == b"lsct").unwrap();
    bytes[pos + 8..pos + 12].copy_from_slice(&1u32.to_be_bytes());
    assert!(decode(&bytes).is_err());
    for _ in 0..128 {
        image.layers = vec![PsdNode::Group(PsdGroup {
            name: String::new(),
            opacity: 255,
            blend: None,
            visible: true,
            open: true,
            clipping: false,
            locks: Locks::default(),
            mask: None,
            children: image.layers,
        })];
    }
    assert!(matches!(
        decode(&encode(&image, true).unwrap()),
        Err(PsdError::Unsupported(_))
    ));
}

/// One layer record as a minimal parser independent of `decode` sees it.
#[derive(Debug)]
struct RawRecord {
    channels: Vec<i16>,
    key: [u8; 4],
    opacity: u8,
    clipping: u8,
    flags: u8,
    mask: Vec<u8>,
    blocks: Vec<([u8; 4], Vec<u8>)>,
}
impl RawRecord {
    fn block(&self, key: &[u8; 4]) -> Option<&[u8]> {
        self.blocks
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, d)| d.as_slice())
    }
    fn name(&self) -> String {
        let d = self.block(b"luni").unwrap();
        let n = u32::from_be_bytes(d[..4].try_into().unwrap()) as usize;
        let units: Vec<u16> = d[4..4 + 2 * n]
            .chunks(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).unwrap()
    }
}
/// Composite channel count, layer count, resources and records.
fn parse_file(b: &[u8], big: bool) -> (u16, i16, Vec<u8>, Vec<RawRecord>) {
    let mut p = 0usize;
    let mut take = |n: usize| {
        let s = &b[p..p + n];
        p += n;
        s.to_vec()
    };
    let be = |s: Vec<u8>| s.iter().fold(0u64, |a, &x| a << 8 | u64::from(x));
    let head = take(26);
    let channels = u16::from_be_bytes([head[12], head[13]]);
    let n = be(take(4)) as usize;
    take(n);
    let n = be(take(4)) as usize;
    let resources = take(n);
    let len = if big { 8 } else { 4 };
    be(take(len));
    be(take(len));
    let count = i16::from_be_bytes(take(2).try_into().unwrap());
    let mut recs = Vec::new();
    for _ in 0..count.unsigned_abs() {
        take(16);
        let nc = be(take(2));
        let channels = (0..nc)
            .map(|_| {
                let id = i16::from_be_bytes(take(2).try_into().unwrap());
                take(len);
                id
            })
            .collect();
        assert_eq!(take(4), b"8BIM");
        let key: [u8; 4] = take(4).try_into().unwrap();
        let f = take(4);
        let extra = be(take(4)) as usize;
        let body = take(extra);
        let mut r = Reader { d: &body };
        let mask = r.section(false).unwrap().d.to_vec();
        r.section(false).unwrap();
        let nl = r.u8().unwrap() as usize;
        r.take(nl + (4 - (nl + 1) % 4) % 4).unwrap();
        let mut blocks = Vec::new();
        while !r.d.is_empty() {
            assert_eq!(r.take(4).unwrap(), b"8BIM");
            let k: [u8; 4] = r.array().unwrap();
            let d = r.section(false).unwrap().d.to_vec();
            r.take(d.len() % 2).unwrap();
            blocks.push((k, d));
        }
        recs.push(RawRecord {
            channels,
            key,
            opacity: f[0],
            clipping: f[1],
            flags: f[2],
            mask,
            blocks,
        });
    }
    (channels, count, resources, recs)
}

fn sai_image() -> PsdImage {
    let mut shade = layer("shade");
    shade.blend = BlendMode::Shade;
    shade.opacity = 77;
    let mut ts = layer("ts");
    ts.blend = BlendMode::TsHardMix;
    ts.opacity = 90;
    let mut mix = layer("mix");
    mix.blend = BlendMode::HardMix;
    mix.opacity = 40;
    mix.locks = Locks {
        paint: true,
        position: true,
        ..Locks::default()
    };
    let mut top = layer("top");
    top.visible = false;
    top.blend = BlendMode::TsDifference;
    let folder_mask = PsdMask {
        left: 1,
        top: 0,
        width: 2,
        height: 2,
        data: vec![255, 0, 128, 255],
        default: 255,
        enabled: true,
        relative: false,
    };
    PsdImage {
        width: 4,
        height: 3,
        composite: (0..48)
            .map(|i| if i % 4 == 3 { 255 } else { (i * 5) as u8 })
            .collect(),
        background: Some([10, 20, 30]),
        resolution: Some(sumi_core::DEFAULT_RESOLUTION),
        display_units: [0; 2],
        layers: vec![
            PsdNode::Group(PsdGroup {
                name: "组".into(),
                opacity: 200,
                blend: None,
                visible: true,
                open: false,
                clipping: true,
                locks: Locks {
                    all: true,
                    alpha: true,
                    ..Locks::default()
                },
                mask: Some(folder_mask),
                children: vec![
                    PsdNode::Layer(shade),
                    PsdNode::Layer(ts),
                    PsdNode::Layer(mix),
                ],
            }),
            PsdNode::Layer(top),
        ],
    }
}

#[test]
fn psd_records_follow_sais_writer() {
    for big in [false, true] {
        let image = sai_image();
        let bytes = encode(&image, big).unwrap();
        let (channels, count, res, recs) = parse_file(&bytes, big);
        // Opaque paper: RGB composite, positive count, "背景" at the bottom.
        assert_eq!((channels, count), (3, 7));
        let names: Vec<_> = recs.iter().map(RawRecord::name).collect();
        assert_eq!(
            names,
            ["背景", "</Layer group>", "shade", "ts", "mix", "组", "top"]
        );
        let bg = &recs[0];
        assert_eq!(bg.channels, [0, 1, 2]);
        assert_eq!((bg.key, bg.opacity, bg.flags), (*b"norm", 255, 8));
        assert_eq!(bg.block(b"lspf"), Some(&5u32.to_be_bytes()[..]));
        let end = &recs[1];
        assert_eq!((end.key, end.opacity, end.flags), (*b"norm", 255, 0x18));
        assert_eq!(end.block(b"lsct"), Some(&3u32.to_be_bytes()[..]));
        // Fill modes: record opacity 255, iOpa, tsly = 0.
        let shade = &recs[2];
        assert_eq!((shade.key, shade.opacity, shade.flags), (*b"lbrn", 255, 8));
        assert_eq!(shade.block(b"iOpa"), Some(&[77, 0, 0, 0][..]));
        assert_eq!(shade.block(b"tsly"), Some(&[0; 4][..]));
        assert_eq!(shade.block(b"lspf"), None);
        // [TS] Hard Mix: the plain Photoshop mode.
        let ts = &recs[3];
        assert_eq!((ts.key, ts.opacity), (*b"hMix", 90));
        assert!(ts.block(b"tsly").is_none() && ts.block(b"iOpa").is_none());
        let mix = &recs[4];
        assert_eq!((mix.key, mix.opacity), (*b"hMix", 255));
        assert_eq!(mix.block(b"iOpa"), Some(&[40, 0, 0, 0][..]));
        assert_eq!(mix.block(b"lspf"), Some(&6u32.to_be_bytes()[..]));
        // The folder record: norm + lsct pass, clipping, mask, locks.
        let folder = &recs[5];
        assert_eq!(
            (folder.key, folder.opacity, folder.clipping, folder.flags),
            (*b"norm", 200, 1, 0x19)
        );
        let mut lsct = 2u32.to_be_bytes().to_vec();
        lsct.extend(b"8BIMpass");
        assert_eq!(folder.block(b"lsct"), Some(&lsct[..]));
        assert_eq!(folder.channels, [-1, 0, 1, 2, -2]);
        assert_eq!(folder.mask.len(), 20);
        assert_eq!(
            &folder.mask[..16],
            &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3]
        );
        assert_eq!(&folder.mask[16..18], &[255, 0]);
        assert_eq!(
            folder.block(b"lspf"),
            Some(&0x8000_0001u32.to_be_bytes()[..])
        );
        let top = &recs[6];
        assert_eq!((top.key, top.flags), (*b"diff", 0x0a));
        // ResolutionInfo: 96 ppi as 16.16, PPI, cm.
        let mut info = b"8BIM\x03\xed\0\0".to_vec();
        info.extend(16u32.to_be_bytes());
        for _ in 0..2 {
            info.extend((96u32 << 16).to_be_bytes());
            info.extend([0, 1, 0, 2]);
        }
        assert_eq!(res, info);
        // Everything comes back; the composite is RGB, so alpha is 255.
        assert_eq!(decode(&bytes).unwrap(), image);
    }
}

/// A 1×1 PSD with one layer record of the given key, opacity and blocks.
fn one_layer(key: &[u8; 4], opacity: u8, blocks: &[(&[u8; 4], &[u8])], res: &[u8]) -> Vec<u8> {
    let mut extra = vec![0; 8];
    extra.extend([0, 0, 0, 0]);
    for (k, d) in blocks {
        extra.extend(block(k, d));
    }
    let mut info = (-1i16).to_be_bytes().to_vec();
    for v in [0i32, 0, 1, 1] {
        info.extend(v.to_be_bytes());
    }
    info.extend(4u16.to_be_bytes());
    for id in [-1i16, 0, 1, 2] {
        info.extend(id.to_be_bytes());
        info.extend(3u32.to_be_bytes());
    }
    info.extend(b"8BIM");
    info.extend(key);
    info.extend([opacity, 0, 8, 0]);
    info.extend((extra.len() as u32).to_be_bytes());
    info.extend(extra);
    for v in [200, 1, 2, 3] {
        info.extend([0, 0, v]);
    }
    let mut file = header(false, 4, 8, 3, 1, 1);
    // `header` ends with empty color-mode and resource sections.
    file.truncate(file.len() - 4);
    file.extend((res.len() as u32).to_be_bytes());
    file.extend(res);
    file.extend((info.len() as u32 + 8).to_be_bytes());
    file.extend((info.len() as u32).to_be_bytes());
    file.extend(info);
    file.extend(0u32.to_be_bytes());
    file.extend([0, 0, 1, 2, 3, 200]);
    file
}
fn read_one(file: &[u8]) -> PsdLayer {
    match decode(file).unwrap().layers.remove(0) {
        PsdNode::Layer(l) => l,
        PsdNode::Group(_) => panic!("expected a layer"),
    }
}

#[test]
fn psd_reader_follows_sais_tsly_and_sai1_rules() {
    let off: &[u8] = &[0; 4];
    for (key, opacity, blocks, mode, want) in [
        // Fill keys with tsly = 0 become fill modes at iOpa (255 without).
        (
            b"diff",
            255,
            vec![(b"tsly", off), (b"iOpa", &[50u8][..])],
            BlendMode::Difference,
            50,
        ),
        (b"lbrn", 100, vec![(b"tsly", off)], BlendMode::Shade, 255),
        // Other keys in SAI's switch range keep the mode but take iOpa.
        (
            b"dkCl",
            100,
            vec![(b"tsly", off), (b"iOpa", &[30][..])],
            BlendMode::DarkerColor,
            30,
        ),
        // Outside the range, or without tsly = 0, iOpa is ignored.
        (
            b"norm",
            100,
            vec![(b"tsly", off), (b"iOpa", &[30][..])],
            BlendMode::Normal,
            100,
        ),
        (
            b"lbrn",
            100,
            vec![(b"iOpa", &[30][..])],
            BlendMode::LinearBurn,
            100,
        ),
        (
            b"lbrn",
            100,
            vec![(b"tsly", &[1, 0, 0, 0][..])],
            BlendMode::LinearBurn,
            100,
        ),
        (b"hMix", 90, vec![], BlendMode::TsHardMix, 90),
    ] {
        let l = read_one(&one_layer(key, opacity, &blocks, &[]));
        assert_eq!((l.blend, l.opacity), (mode, want), "{key:?}");
    }
    // lspf replaces the flags byte's transparency bit.
    let l = read_one(&one_layer(
        b"norm",
        255,
        &[(b"lspf", &[0x80, 0, 0, 2])],
        &[],
    ));
    assert_eq!(
        l.locks,
        Locks {
            paint: true,
            all: true,
            ..Locks::default()
        }
    );

    // EXIF Software "PaintTool SAI 1.0": the linear modes are SAI 1's
    // Shade/Shine without tsly, and tsly means nothing else.
    let mut exif = b"II*\0".to_vec();
    exif.extend(8u32.to_le_bytes());
    exif.extend(1u16.to_le_bytes());
    exif.extend(0x131u16.to_le_bytes());
    exif.extend(2u16.to_le_bytes());
    exif.extend(18u32.to_le_bytes());
    exif.extend(26u32.to_le_bytes());
    exif.extend(0u32.to_le_bytes());
    exif.extend(b"PaintTool SAI 1.0\0");
    let mut res = b"8BIM\x04\x22\0\0".to_vec();
    res.extend((exif.len() as u32).to_be_bytes());
    res.extend(&exif);
    for (key, opacity, blocks, mode, want) in [
        (b"lddg", 120, vec![], BlendMode::Shine, 120),
        (
            b"lLit",
            255,
            vec![(b"iOpa", &[60u8][..])],
            BlendMode::ShadeShine,
            60,
        ),
        (
            b"idiv",
            100,
            vec![(b"tsly", off), (b"iOpa", &[20][..])],
            BlendMode::ColorBurn,
            100,
        ),
    ] {
        let l = read_one(&one_layer(key, opacity, &blocks, &res));
        assert_eq!((l.blend, l.opacity), (mode, want), "{key:?}");
    }
    // Another program's name is no SAI 1 file.
    let at = res.len() - 4;
    res[at] = b'2';
    let l = read_one(&one_layer(b"lddg", 120, &[], &res));
    assert_eq!(l.blend, BlendMode::LinearDodge);
}

#[test]
fn psd_paper_layer_rules() {
    // A paper-only file keeps no layers.
    let mut image = sai_image();
    image.layers.clear();
    let back = decode(&encode(&image, false).unwrap()).unwrap();
    assert!(back.layers.is_empty());
    assert_eq!(back.background, Some([10, 20, 30]));
    // A uniform canvas-sized layer with a transparency channel stays a
    // layer; above SAI's paper layer it is kept as it is.
    let mut flat = layer("flat");
    (flat.left, flat.top, flat.width, flat.height) = (0, 0, 4, 3);
    flat.rgba = [9, 9, 9, 255].repeat(12);
    image.background = None;
    image.layers = vec![PsdNode::Layer(flat.clone())];
    let back = decode(&encode(&image, false).unwrap()).unwrap();
    assert_eq!((back.background, back.layers.len()), (None, 1));
    image.background = Some([1, 2, 3]);
    let back = decode(&encode(&image, true).unwrap()).unwrap();
    assert_eq!(back.background, Some([1, 2, 3]));
    assert_eq!(back.layers, [PsdNode::Layer(flat)]);
}

#[test]
fn preview_uses_the_selected_16_bit_layer_count() {
    for big in [false, true] {
        for count in [1i16, -1] {
            let mut lm = Vec::new();
            put_len(&mut lm, 2, big).unwrap();
            lm.extend((-count).to_be_bytes());
            lm.extend([0; 4]);
            lm.extend(b"8BIMLr16");
            put_len(&mut lm, 2, big).unwrap();
            lm.extend(count.to_be_bytes());
            let mut file = header(big, 3, 16, 1, 1, 1);
            put_len(&mut file, lm.len(), big).unwrap();
            file.extend(lm);
            file.extend(compressed(&[0x20, 0x20, 0x80, 0x80, 0, 0], 0, 16, 2, big));
            let alpha = if count < 0 { 128 } else { 255 };
            assert_eq!(decode_composite(&file).unwrap().2, [32, 32, 32, alpha]);
        }
    }
}

#[test]
fn preview_of_opaque_paper_ignores_saved_selection() {
    let opaque = PsdImage {
        width: 1,
        height: 1,
        layers: Vec::new(),
        composite: vec![210, 30, 15, 255],
        background: Some([210, 30, 15]),
        resolution: None,
        display_units: [0; 2],
    };
    let mut previews = Vec::new();
    for big in [false, true] {
        let base = encode(&opaque, big).unwrap();
        let mut sections = Reader { d: &base[26..] };
        sections.section(false).unwrap();
        sections.section(false).unwrap();
        let mut layers = sections.section(big).unwrap();
        let data = layers.d;
        // Positive layer count: no merged transparency. Channel four is a
        // user alpha channel named "Mask" (resource 1006).
        assert_eq!(layers.section(big).unwrap().u16().unwrap(), 1);
        let names = b"8BIM\x03\xee\0\0\0\0\0\x05\x04Mask\0";
        let mut file = header(big, 4, 8, 3, 1, 1);
        file[30..34].copy_from_slice(&(names.len() as u32).to_be_bytes());
        file.extend(names);
        put_len(&mut file, data.len(), big).unwrap();
        file.extend(data);
        file.extend(compressed(&[210, 30, 15, 0], 1, 8, 1, big));
        let opened = crate::load_psd_bytes(&file).unwrap();
        assert_eq!(opened.doc.render_rgba8(), opaque.composite);
        previews.push(decode_composite(&file).unwrap().2);
    }
    assert_eq!(previews, vec![opaque.composite; 2]);
}
