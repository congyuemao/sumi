use super::*;
use crate::{
    Color,
    tile::{ONE, TILE},
};
use ab_glyph::{Font, ScaleFont};

fn run(text: &str) -> TextRun {
    TextRun {
        text: text.into(),
        font: "Arial".into(),
        size: 40.,
        color: Color::BLACK,
        bold: false,
        italic: false,
    }
}

fn installed(name: &str) -> Option<std::sync::Arc<fonts::Face>> {
    let face = fonts::font(name, false, false);
    if face.is_none() {
        eprintln!("Skipping font-dependent test: {name} is not installed");
    }
    face
}

#[cfg(windows)]
#[test]
fn hinting_keeps_distinct_fallback_glyphs() {
    let Some(arial) = installed("Arial") else {
        return;
    };
    if ['甲', '乙']
        .into_iter()
        .any(|ch| arial.font.glyph_id(ch).0 != 0 || fonts::fallback(ch, false, false).is_none())
    {
        return;
    }
    let paint = |ch, hint| {
        let mut text = TextLayer::new([0.0, 0.0], run(ch));
        text.set_hinted(hint);
        render(&text, (64, 64))
    };
    assert!(
        paint("甲", false) != paint("乙", false),
        "fixture needs distinct fallback glyphs"
    );
    assert!(
        paint("甲", true) != paint("乙", true),
        "hinting replaced different CJK characters with the same glyph"
    );
}

#[test]
fn imported_text_clamps_size_and_origin_and_rejects_nonfinite_transforms() {
    let mut layer = TextLayer::new([1e20, -1e20], run("A"));
    layer.runs[0].size = 1e7;
    let parsed = parse(&to_bytes(&layer)).unwrap();
    assert_eq!(parsed.origin, [1e7, -1e7]);
    assert_eq!(parsed.runs[0].size, 1000.);
    layer.runs[0].size = 0.;
    assert_eq!(parse(&to_bytes(&layer)).unwrap().runs[0].size, 0.01);
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        layer.origin[0] = value;
        assert!(parse(&to_bytes(&layer)).is_none());
        layer.origin[0] = 0.;
        layer.matrix[0] = value;
        assert!(parse(&to_bytes(&layer)).is_none());
        layer.matrix[0] = 1.;
    }
}

#[test]
fn imported_text_rejects_excess_characters_and_runs() {
    let layer = TextLayer::new([0.; 2], run(&" ".repeat(65_537)));
    assert!(parse(&to_bytes(&layer)).is_none());
    let mut layer = TextLayer::new([0.; 2], run("a"));
    layer.runs = (0..4097)
        .map(|i| {
            let mut run = run("a");
            run.bold = i % 2 == 0;
            run
        })
        .collect();
    assert!(parse(&to_bytes(&layer)).is_none());
}

#[test]
fn imported_text_bounds_font_names_and_raster_work() {
    let mut layer = TextLayer::new([0.; 2], run("A"));
    layer.runs[0].font = "f".repeat(257);
    assert!(parse(&to_bytes(&layer)).is_none());
    layer.runs[0].font = "Arial".into();
    layer.runs[0].text = "W".repeat(68);
    layer.runs[0].size = 1000.;
    layer.matrix = [0.001, 0., 0., 0.001];
    assert!(parse(&to_bytes(&layer)).is_none());
}

fn record(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    out.extend(tag);
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
}

// Built independently of the writer: includes the legacy pixel-size tag,
// unknown style bits, header bits, an extension record and a matrix tail.
fn fixture(empty: bool) -> Vec<u8> {
    let mut out = b"text".to_vec();
    out.extend(10f64.to_le_bytes());
    out.extend(12f64.to_le_bytes());
    out.extend([0x81, 0x37, 1, 100]);
    let mut matrix: Vec<_> = [1.2f64, 0.3, -0.4, 0.9]
        .into_iter()
        .flat_map(f64::to_le_bytes)
        .collect();
    matrix.extend([9, 8]);
    record(&mut out, b"tvec", &matrix);
    record(&mut out, b"more", &[7, 6, 5]);
    let mut data = Vec::new();
    if !empty {
        data.extend(2u32.to_le_bytes());
        for font in ["Arial", "Microsoft YaHei"] {
            data.extend((font.len() as u16).to_le_bytes());
            for c in font.encode_utf16() {
                data.extend(c.to_le_bytes());
            }
            data.extend([0, 0]);
        }
        let words: [u32; 13] = [
            0x01000000,
            0x03000028,
            'H' as u32,
            'i' as u32,
            0x01000001,
            0x0200004c,
            0x0500101d,
            0x04123456,
            '你' as u32,
            0x02000000,
            0x04000000,
            '好' as u32,
            0,
        ];
        let stream: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        record(&mut data, b"text", &stream);
        data.extend([0; 4]);
    }
    record(&mut out, b"data", &data);
    out.extend([0; 4]);
    out
}

#[test]
fn text_block_round_trips_opaque_and_known_fields() {
    for empty in [false, true] {
        let bytes = fixture(empty);
        let mut layer = parse(&bytes).unwrap();
        assert_eq!(to_bytes(&layer), bytes);
        assert!(layer.vertical);
        assert_eq!(layer.matrix, [1.2, 0.3, -0.4, 0.9]);
        if empty {
            assert!(layer.runs.is_empty());
        } else {
            assert_eq!(layer.plain_text(), "Hi你好");
            assert_eq!(layer.runs.len(), 3);
            assert!(layer.runs[1].bold && layer.runs[1].italic);
            assert_eq!(layer.runs[1].size, 41.25);
            assert_eq!(layer.runs[1].color, Color([0x12, 0x34, 0x56]));
        }
        layer.origin = [3., 4.];
        layer.vertical = false;
        layer.matrix[0] = 2.;
        let encoded = to_bytes(&layer);
        assert_eq!(encoded[20..24], [0x80, 0x37, 1, 100]);
        let parsed = parse(&encoded).unwrap();
        assert_eq!(parsed.origin, layer.origin);
        assert_eq!(parsed.matrix, layer.matrix);
        assert_eq!(parsed.runs, layer.runs);
    }
}

#[test]
fn text_writer_emits_only_attribute_changes() {
    let mut layer = TextLayer::new([10., 10.], run("Hi"));
    layer.runs.push(run("!"));
    let bytes = to_bytes(&layer);
    assert_eq!(&bytes[..4], b"text");
    assert_eq!(&bytes[24..32], b"tvec\x20\0\0\0");
    assert_eq!(&bytes[64..68], b"data");
    // font count, five UTF-16 code units, terminating NUL, nested text header.
    assert_eq!(u32::from_le_bytes(bytes[72..76].try_into().unwrap()), 1);
    assert_eq!(&bytes[90..94], b"text");
    let words: Vec<_> = bytes[98..118]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_le_bytes(*b))
        .collect();
    assert_eq!(
        words,
        vec![0x01000000, 0x05000fa0, 'H' as u32, 'i' as u32, '!' as u32]
    );
    assert_eq!(parse(&bytes).unwrap().plain_text(), "Hi!");
    layer.runs.clear();
    let bytes = to_bytes(&layer);
    assert_eq!(bytes.len(), 76);
    assert_eq!(&bytes[68..], [0; 8]);
    assert_eq!(to_bytes(&parse(&bytes).unwrap()), bytes);
    let mut layer = parse(&fixture(false)).unwrap();
    layer.runs[0].text.push('!');
    assert_eq!(parse(&to_bytes(&layer)).unwrap().runs, layer.runs);
}

#[test]
fn text_parser_rejects_every_truncated_prefix_and_bad_lengths() {
    for bytes in [
        fixture(false),
        fixture(true),
        to_bytes(&TextLayer::new([0., 0.], run("Hi"))),
    ] {
        for n in 0..bytes.len() {
            assert!(parse(&bytes[..n]).is_none(), "prefix {n}");
        }
        let mut bad = bytes.clone();
        bad[28..32].fill(255);
        assert!(parse(&bad).is_none());
    }
}

#[test]
fn text_system_font_names() {
    let names = system_fonts();
    assert!(
        names
            .windows(2)
            .all(|p| p[0].to_lowercase() < p[1].to_lowercase())
    );
    assert!(
        names
            .iter()
            .all(|n| !n.starts_with('@') && n.encode_utf16().count() <= 31)
    );
    #[cfg(windows)]
    {
        let dirs = fonts::directories();
        if dirs.iter().any(|p| p.is_dir()) {
            assert!(!names.is_empty());
        }
        if dirs.iter().any(|p| p.join("arial.ttf").exists()) {
            assert!(names.contains(&"Arial".into()));
        }
        if dirs.iter().any(|p| p.join("msyh.ttc").exists()) {
            assert!(names.contains(&"Microsoft YaHei".into()));
        }
    }
}

#[test]
fn text_render_coverage_bounds_styles_and_fallback() {
    if installed("Arial").is_none() {
        return;
    }
    let mut layer = TextLayer::new([10., 10.], run("Hi"));
    let tiles = render(&layer, (200, 100));
    assert!(tiles.values().any(|t| t.raw().iter().any(|p| p[3] == ONE)));
    assert_eq!(tiles, render(&layer, (200, 100)));
    let b = bounds(&layer).unwrap();
    for (&(tx, ty), tile) in &tiles {
        for (i, p) in tile.raw().iter().enumerate() {
            if p[3] == 0 {
                continue;
            }
            let (x, y) = (
                tx * TILE as i32 + (i % TILE) as i32,
                ty * TILE as i32 + (i / TILE) as i32,
            );
            assert!(x as f64 >= b[0] && y as f64 >= b[1] && (x as f64) < b[2] && (y as f64) < b[3]);
            assert!((0..200).contains(&x) && (0..100).contains(&y));
            assert_eq!(&p[..3], &[0; 3]);
        }
    }
    layer.runs[0].bold = true;
    let bold = fonts::font("Arial", true, false).unwrap();
    let advance: f32 = "Hi"
        .chars()
        .map(|ch| {
            bold.font.as_scaled(40.).h_advance(bold.font.glyph_id(ch))
                + if bold.bold { 0. } else { 40. / 34. }
        })
        .sum();
    assert!((caret_positions(&layer)[2][0][0] - 10. - f64::from(advance)).abs() < 1e-5);
    assert_ne!(tiles, render(&layer, (200, 100)));
    layer.vertical = true;
    layer.origin = [70., 10.];
    let v = bounds(&layer).unwrap();
    assert!(v[3] - v[1] > v[2] - v[0]);
    assert!(!render(&layer, (200, 100)).is_empty());
    layer.vertical = false;
    layer.runs[0].text = "你好".into();
    // Check real glyph availability, so tofu alone cannot satisfy this test.
    if let Some(f) = fonts::fallback('你', false, false) {
        assert_ne!(f.font.glyph_id('你').0, 0);
        assert!(!render(&layer, (200, 100)).is_empty());
        layer.runs[0].font = "No such installed family".into();
        assert!(!render(&layer, (200, 100)).is_empty());
    } else {
        eprintln!("Skipping fallback assertions: no installed face covers U+4F60");
    }
}

#[test]
fn text_carets_newlines_transforms_and_empty_ink() {
    let mut layer = TextLayer::new([30., 40.], run("A\n😀"));
    let c = caret_positions(&layer);
    assert_eq!(c.len(), 4);
    assert_eq!(c[2][0][0], 30.);
    assert!(c[2][0][1] > c[0][0][1]);
    layer.vertical = true;
    let vertical = caret_positions(&layer);
    assert!(vertical.iter().all(|c| c[0][1] == c[1][1]));
    assert!(vertical[2][1][0] < vertical[0][1][0]);
    layer.matrix = [2., 0.5, 0.25, 3.];
    let transformed = caret_positions(&layer);
    for (a, b) in vertical.iter().zip(transformed) {
        for (a, b) in a.iter().zip(b) {
            let u = a[0] - 30.;
            let v = a[1] - 40.;
            assert!((b[0] - (30. + 2. * u + 0.25 * v)).abs() < 1e-5);
            assert!((b[1] - (40. + 0.5 * u + 3. * v)).abs() < 1e-5);
        }
    }
    layer.runs[0].text.clear();
    assert_eq!(caret_positions(&layer).len(), 1);
    assert!(bounds(&layer).is_none());
    assert!(render(&layer, (200, 100)).is_empty());
    layer.runs[0].text = "   ".into();
    assert!(bounds(&layer).is_none());
}

#[test]
fn text_colored_italic_clips_across_tiles() {
    if installed("Arial").is_none() {
        return;
    }
    let mut layer = TextLayer::new([245., -8.], run("HiHi"));
    layer.runs[0].color = Color([255, 64, 0]);
    layer.runs[0].italic = true;
    layer.matrix = [1., 0.1, 0.2, 1.];
    let tiles = render(&layer, (280, 30));
    assert!(tiles.contains_key(&(0, 0)) && tiles.contains_key(&(1, 0)));
    let b = bounds(&layer).unwrap();
    let mut antialiased = false;
    for (&(tx, ty), tile) in &tiles {
        for (i, p) in tile.raw().iter().enumerate() {
            if p[3] == 0 {
                continue;
            }
            let x = tx * TILE as i32 + (i % TILE) as i32;
            let y = ty * TILE as i32 + (i / TILE) as i32;
            assert!((0..280).contains(&x) && (0..30).contains(&y));
            assert!(x as f64 >= b[0] && y as f64 >= b[1] && (x as f64) < b[2] && (y as f64) < b[3]);
            assert_eq!(p[0], p[3]);
            assert_eq!(p[2], 0);
            assert!(p[1] <= p[3]);
            antialiased |= p[3] < ONE;
        }
    }
    assert!(antialiased);
    layer.origin = [-1000., -1000.];
    assert!(render(&layer, (280, 30)).is_empty());
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-5, "{a} != {b}");
}

fn ink(layer: &TextLayer) -> u64 {
    render(layer, (512, 512))
        .values()
        .flat_map(|t| t.raw())
        .map(|p| u64::from(p[3]))
        .sum()
}

fn ink_bounds(layer: &TextLayer, channel: Option<usize>) -> [i32; 4] {
    let mut b = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
    let conservative = bounds(layer).unwrap();
    for ((tx, ty), tile) in render(layer, (512, 512)) {
        for (i, p) in tile.raw().iter().enumerate() {
            if p[channel.unwrap_or(3)] == 0 {
                continue;
            }
            let x = tx * TILE as i32 + (i % TILE) as i32;
            let y = ty * TILE as i32 + (i / TILE) as i32;
            assert!(f64::from(x) >= conservative[0] && f64::from(x) < conservative[2]);
            assert!(f64::from(y) >= conservative[1] && f64::from(y) < conservative[3]);
            b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
        }
    }
    assert!(b[0] < b[2] && b[1] < b[3]);
    b
}

#[test]
fn text_line_metrics_ignore_gap_and_align_mixed_sizes() {
    for name in ["Arial", "Microsoft YaHei"] {
        let Some(face) = installed(name) else {
            continue;
        };
        let mut layer = TextLayer::new([20., 20.], run("A\nA"));
        layer.runs[0].font = name.into();
        layer.runs[0].size = 24.;
        let scaled = face.font.as_scaled(24.);
        let height = scaled.ascent() - scaled.descent();
        close(f64::from(height), 24.);
        let l = layout::layout(&layer);
        close(
            f64::from(
                l.glyphs[1].outline.glyph().position.y - l.glyphs[0].outline.glyph().position.y,
            ),
            f64::from(height),
        );
        let c = caret_positions(&layer);
        close(c[2][0][1] - c[0][0][1], f64::from(height));
        close(c[0][1][1] - c[0][0][1], f64::from(height));
        eprintln!(
            "{name} 24px: ascent={}, descent={}, excluded line_gap={}",
            scaled.ascent(),
            -scaled.descent(),
            scaled.line_gap()
        );

        layer.runs[0].text = "A".into();
        let mut large = layer.runs[0].clone();
        large.text = "A\nA".into();
        large.size = 48.;
        layer.runs.push(large);
        let l = layout::layout(&layer);
        let a = l.glyphs[0].outline.glyph().position.y;
        let b = l.glyphs[1].outline.glyph().position.y;
        close(f64::from(a), f64::from(b));
        close(f64::from(a), f64::from(face.font.as_scaled(48.).ascent()));
        let c = caret_positions(&layer);
        for caret in &c[..3] {
            close(caret[1][1] - caret[0][1], 48.);
        }
        close(c[3][0][1] - c[0][0][1], 48.);
    }
}

#[test]
fn text_empty_lines_use_current_size_and_controls_are_breaks() {
    let mut layer = TextLayer::new([0., 0.], run("\n"));
    layer.runs[0].size = 24.;
    let mut next = run("\t\r");
    next.size = 48.;
    layer.runs.push(next);
    for vertical in [false, true] {
        layer.vertical = vertical;
        let c = caret_positions(&layer);
        assert_eq!(c.len(), 4);
        for (i, offset) in [0., 24., 72., 120.].into_iter().enumerate() {
            let width = if i == 0 { 24. } else { 48. };
            if vertical {
                assert_eq!(c[i], [[-offset - width, 0.], [-offset, 0.]]);
            } else {
                assert_eq!(c[i], [[0., offset], [0., offset + width]]);
            }
        }
        assert!(bounds(&layer).is_none());
    }
}

#[test]
fn text_mixed_fonts_use_separate_ascent_and_descent_maxima() {
    let (Some(arial), Some(yahei)) = (installed("Arial"), installed("Microsoft YaHei")) else {
        return;
    };
    let mut layer = TextLayer::new([0., 0.], run("A"));
    let mut cjk = run("中\nA");
    cjk.font = "Microsoft YaHei".into();
    layer.runs.push(cjk);
    let ascent = arial
        .font
        .as_scaled(40.)
        .ascent()
        .max(yahei.font.as_scaled(40.).ascent());
    let descent = (-arial.font.as_scaled(40.).descent()).max(-yahei.font.as_scaled(40.).descent());
    let l = layout::layout(&layer);
    close(
        f64::from(l.glyphs[0].outline.glyph().position.y),
        f64::from(ascent),
    );
    close(
        f64::from(l.glyphs[1].outline.glyph().position.y),
        f64::from(ascent),
    );
    close(
        caret_positions(&layer)[3][0][1],
        f64::from(ascent + descent),
    );
    // Missing CJK in the primary face must contribute the actual fallback metrics.
    layer.runs[1].font = "Arial".into();
    if arial.font.glyph_id('中').0 == 0 {
        let fallback = fonts::fallback('中', false, false).unwrap();
        let scaled = fallback.font.as_scaled(40.);
        let expected = arial.font.as_scaled(40.).ascent().max(scaled.ascent())
            + (-arial.font.as_scaled(40.).descent()).max(-scaled.descent());
        close(caret_positions(&layer)[3][0][1], f64::from(expected));
    }
}

#[test]
fn text_yahei_bold_uses_real_face_metrics_and_ink() {
    let Some(regular) = installed("Microsoft YaHei") else {
        return;
    };
    let bold = fonts::font("Microsoft YaHei", true, false).unwrap();
    if !fonts::index()
        .iter()
        .any(|e| e.name == "Microsoft YaHei" && e.bold && !e.italic)
    {
        eprintln!("Skipping real bold test: Microsoft YaHei bold is not installed");
        return;
    }
    assert!(bold.bold && !bold.italic);
    let entry = fonts::index()
        .iter()
        .find(|e| e.name == "Microsoft YaHei" && e.bold && !e.italic)
        .unwrap();
    assert_eq!(bold.font.as_slice(), std::fs::read(&entry.path).unwrap());
    let bytes = std::fs::read(&entry.path).unwrap();
    assert!(
        ttf_parser::Face::parse(&bytes, entry.index)
            .unwrap()
            .is_bold()
    );
    eprintln!(
        "YaHei bold face: {} index {}",
        entry.path.display(),
        entry.index
    );
    let mut layer = TextLayer::new([20., 20.], run("中A"));
    layer.runs[0].font = "Microsoft YaHei".into();
    layer.runs[0].size = 64.;
    let regular_ink = ink(&layer);
    layer.runs[0].bold = true;
    assert!(ink(&layer) * 100 > regular_ink * 115);
    assert_eq!(layout::layout(&layer).glyphs.len(), 2);
    let expected: f32 = "中A"
        .chars()
        .map(|c| bold.font.as_scaled(64.).h_advance(bold.font.glyph_id(c)))
        .sum();
    close(caret_positions(&layer)[2][0][0] - 20., f64::from(expected));
    let old: f32 = "中A"
        .chars()
        .map(|c| {
            regular
                .font
                .as_scaled(64.)
                .h_advance(regular.font.glyph_id(c))
                + 64. / 12.
        })
        .sum();
    assert!((expected - old).abs() > 0.5);
    close(
        f64::from(layout::layout(&layer).glyphs[0].outline.glyph().position.y),
        f64::from(bold.font.as_scaled(64.).ascent()),
    );
}

#[test]
fn text_arial_italic_and_bold_italic_use_real_faces() {
    let Some(regular) = installed("Arial") else {
        return;
    };
    for bold in [false, true] {
        if !fonts::index()
            .iter()
            .any(|e| e.name == "Arial" && e.bold == bold && e.italic)
        {
            eprintln!("Skipping real italic test: Arial bold={bold} italic face is not installed");
            continue;
        }
        let face = fonts::font("Arial", bold, true).unwrap();
        assert_eq!(face.bold, bold);
        assert!(face.italic);
        assert_ne!(face.font.as_slice(), regular.font.as_slice());
        let entry = fonts::index()
            .iter()
            .find(|e| e.name == "Arial" && e.bold == bold && e.italic)
            .unwrap();
        assert_eq!(face.font.as_slice(), std::fs::read(&entry.path).unwrap());
        let mut layer = TextLayer::new([30., 30.], run("A"));
        layer.runs[0].italic = true;
        layer.runs[0].bold = bold;
        let l = layout::layout(&layer);
        assert_eq!(l.glyphs.len(), 1);
        close(
            caret_positions(&layer)[1][0][0] - 30.,
            f64::from(face.font.as_scaled(40.).h_advance(face.font.glyph_id('A'))),
        );
        // Exact ink extents of the real outline: no additional synthetic shear.
        let bb = l.glyphs[0].outline.px_bounds();
        let b = ink_bounds(&layer, None);
        assert!((b[0] as f32 - 30. - bb.min.x).abs() <= 1.);
        assert!((b[2] as f32 - 30. - bb.max.x).abs() <= 1.);
    }
}

#[test]
fn text_single_face_family_synthesizes_bold_with_coverage_union() {
    let family = fonts::index().iter().find(|entry| {
        !entry.bold
            && !entry.italic
            && fonts::index()
                .iter()
                .filter(|e| e.name.eq_ignore_ascii_case(&entry.name))
                .count()
                == 1
            && fonts::font(&entry.name, false, false).is_some_and(|f| {
                let id = f.font.glyph_id('M');
                id.0 != 0 && f.font.outline(id).is_some()
            })
    });
    let Some(entry) = family else {
        eprintln!("Skipping synthetic bold test: no single regular face family covering M");
        return;
    };
    eprintln!(
        "Synthetic bold family: {} ({})",
        entry.name,
        entry.path.display()
    );
    let face = fonts::font(&entry.name, true, false).unwrap();
    assert!(!face.bold);
    for size in [12., 68.] {
        for vertical in [false, true] {
            let mut layer = TextLayer::new([100., 100.], run("M"));
            layer.runs[0].font = entry.name.clone();
            layer.runs[0].size = size;
            layer.vertical = vertical;
            let regular = render(&layer, (512, 512));
            let regular_ink = ink(&layer);
            let before = caret_positions(&layer);
            let e = (size / 34.).max(0.5);
            layer.runs[0].bold = true;
            let bold = render(&layer, (512, 512));
            assert!(ink(&layer) > regular_ink);
            let after = caret_positions(&layer);
            let axis = usize::from(vertical);
            close(after[1][0][axis] - before[1][0][axis], f64::from(e));
            assert_eq!(layout::layout(&layer).glyphs.len(), 2);
            if e.fract() == 0. {
                // Integer shifts allow an independent pixel-level union check.
                layer.runs[0].bold = false;
                layer.origin[axis] += f64::from(e);
                let shifted = render(&layer, (512, 512));
                for (&key, tile) in &bold {
                    for (i, p) in tile.raw().iter().enumerate() {
                        let a =
                            regular.get(&key).map_or(0, |t| t.raw()[i][3]) as f64 / f64::from(ONE);
                        let b =
                            shifted.get(&key).map_or(0, |t| t.raw()[i][3]) as f64 / f64::from(ONE);
                        let expected = (1. - (1. - a) * (1. - b)) * f64::from(ONE);
                        assert!((f64::from(p[3]) - expected).abs() <= 2.);
                    }
                }
            }
        }
    }
}

#[test]
fn text_vertical_cjk_upright_latin_sideways_columns_and_carets() {
    let Some(face) = installed("Microsoft YaHei") else {
        return;
    };
    let mut layer = TextLayer::new([200., 20.], run("中"));
    layer.runs[0].font = "Microsoft YaHei".into();
    layer.runs[0].size = 48.;
    layer.runs[0].color = Color([255, 0, 0]);
    let horizontal_cjk = ink_bounds(&layer, None);
    layer.runs[0].text = "A".into();
    let horizontal_latin = ink_bounds(&layer, None);
    let mut latin = layer.runs[0].clone();
    latin.color = Color([0, 0, 255]);
    layer.runs[0].text = "中".into();
    layer.runs.push(latin);
    layer.vertical = true;
    let cjk = ink_bounds(&layer, Some(0));
    eprintln!("Microsoft YaHei 48px vertical Han ink: {cjk:?}");
    // Before vertical GSUB, an upright base glyph used its horizontal advance
    // to centre the cell. Compare all four ink edges on this installed face.
    let advance = face.font.as_scaled(48.).h_advance(face.font.glyph_id('中'));
    let old_offset = ((48. + advance) / 2.).round() as i32;
    for edge in [0, 2] {
        assert!((cjk[edge] - (horizontal_cjk[edge] - old_offset)).abs() <= 1);
    }
    for edge in [1, 3] {
        assert!((cjk[edge] - horizontal_cjk[edge]).abs() <= 1);
    }
    let latin = ink_bounds(&layer, Some(2));
    assert!(((cjk[2] - cjk[0]) - (horizontal_cjk[2] - horizontal_cjk[0])).abs() <= 1);
    assert!(((cjk[3] - cjk[1]) - (horizontal_cjk[3] - horizontal_cjk[1])).abs() <= 1);
    assert!(((latin[2] - latin[0]) - (horizontal_latin[3] - horizontal_latin[1])).abs() <= 1);
    assert!(((latin[3] - latin[1]) - (horizontal_latin[2] - horizontal_latin[0])).abs() <= 1);
    assert!(cjk[2] <= 200 && latin[2] <= 200);
    assert!(latin[1] > cjk[1] && latin[3] > cjk[3]);
    let c = caret_positions(&layer);
    assert_eq!(c.len(), 3);
    assert!(c.iter().all(|c| c[0][1] == c[1][1]));
    close(c[0][1][0] - c[0][0][0], 48.);
    let entry = fonts::index()
        .iter()
        .find(|e| e.name == "Microsoft YaHei" && !e.bold && !e.italic)
        .unwrap();
    let bytes = std::fs::read(&entry.path).unwrap();
    let ttf = ttf_parser::Face::parse(&bytes, entry.index).unwrap();
    let vertical = ttf
        .glyph_ver_advance(ttf.glyph_index('中').unwrap())
        .map_or(48., |a| f32::from(a) * 48. / face.font.height_unscaled());
    close(c[1][0][1] - c[0][0][1], f64::from(vertical));
    close(
        c[2][0][1] - c[1][0][1],
        f64::from(face.font.as_scaled(48.).h_advance(face.font.glyph_id('A'))),
    );

    layer.runs[0].text = "中A\n".into();
    layer.runs[1].text = "中A".into();
    let right = ink_bounds(&layer, Some(0));
    let left = ink_bounds(&layer, Some(2));
    for i in [0, 2] {
        assert!((right[i] - left[i] - 48).abs() <= 1);
    }
    assert_eq!((right[1], right[3]), (left[1], left[3]));
    let c = caret_positions(&layer);
    assert_eq!(c.len(), layer.plain_text().chars().count() + 1);
    assert!(c.iter().all(|c| c[0][1] == c[1][1]));
    close(c[0][1][0] - c[3][1][0], 48.);
    close(c[3][0][1], 20.);
}

#[test]
fn text_vertical_yahei_punctuation_preserves_ink_position_and_orientation() {
    let Some(face) = installed("Microsoft YaHei") else {
        return;
    };
    let mut layer = TextLayer::new([200., 20.], run("、。"));
    layer.runs[0].font = "Microsoft YaHei".into();
    layer.runs[0].size = 48.;
    layer.vertical = true;
    let carets = caret_positions(&layer);
    let mut moments = [[0.; 3]; 2];
    for ((tx, ty), tile) in render(&layer, (512, 512)) {
        for (i, p) in tile.raw().iter().enumerate().filter(|(_, p)| p[3] != 0) {
            let x = f64::from(tx * TILE as i32 + (i % TILE) as i32) + 0.5;
            let y = f64::from(ty * TILE as i32 + (i / TILE) as i32) + 0.5;
            let cell = usize::from(y >= carets[1][0][1]);
            let [left, right] = carets[cell];
            assert!(
                (left[0]..right[0]).contains(&x) && (left[1]..carets[cell + 1][0][1]).contains(&y)
            );
            let weight = f64::from(p[3]);
            moments[cell][0] += x * weight;
            moments[cell][1] += y * weight;
            moments[cell][2] += weight;
        }
    }
    for (i, [x, y, weight]) in moments.into_iter().enumerate() {
        let [left, right] = carets[i];
        assert!(weight > 0.);
        eprintln!(
            "Punctuation cell {i}: centroid at ({:.2}, {:.2}) from top left",
            x / weight - left[0],
            y / weight - left[1]
        );
        assert!(x / weight > (left[0] + right[0]) / 2.);
        assert!(y / weight < (left[1] + carets[i + 1][0][1]) / 2.);
    }

    layer.runs[0].text = "「".into();
    layer.runs[0].color = Color([255, 0, 0]);
    let mut closing = layer.runs[0].clone();
    closing.text = "」".into();
    closing.color = Color([0, 0, 255]);
    layer.runs.push(closing);
    for vertical in [false, true] {
        layer.vertical = vertical;
        for channel in [0, 2] {
            let [x0, y0, x1, y1] = ink_bounds(&layer, Some(channel));
            if vertical {
                assert!(x1 - x0 > y1 - y0);
            } else {
                assert!(x1 - x0 < y1 - y0);
            }
        }
    }
    layer.runs.truncate(1);
    for ch in ['ー', '—', '…', '～'] {
        layer.runs[0].text = ch.to_string();
        let [x0, y0, x1, y1] = ink_bounds(&layer, None);
        assert!(y1 - y0 > x1 - x0, "{ch}: [{x0}, {y0}, {x1}, {y1}]");
        let glyph = layout::layout(&layer).glyphs[0].outline.glyph().id;
        assert_ne!(glyph, face.font.glyph_id(ch));
        let carets = caret_positions(&layer);
        let advance = face.vertical_advance(glyph, 48.).unwrap_or(48.);
        close(carets[1][0][1] - carets[0][0][1], f64::from(advance));
    }
}

#[test]
fn text_vertical_dash_without_vertical_features_keeps_sideways_metrics() {
    let Some(face) = installed("Arial") else {
        return;
    };
    if face.has_vertical_forms() {
        eprintln!("Skipping no-vertical-feature test: the installed Arial has vertical features");
        return;
    }
    let mut layer = TextLayer::new([200., 20.], run("—"));
    let horizontal = ink_bounds(&layer, None);
    layer.vertical = true;
    let vertical = ink_bounds(&layer, None);
    assert!(((vertical[3] - vertical[1]) - (horizontal[2] - horizontal[0])).abs() <= 1);
    let base = face.font.glyph_id('—');
    assert_eq!(layout::layout(&layer).glyphs[0].outline.glyph().id, base);
    let carets = caret_positions(&layer);
    close(
        carets[1][0][1] - carets[0][0][1],
        f64::from(face.font.as_scaled(40.).h_advance(base)),
    );
}

#[test]
fn text_vertical_synthetic_italic_follows_glyph_orientation() {
    if installed("Microsoft YaHei").is_none() {
        return;
    }
    if fonts::font("Microsoft YaHei", false, true).unwrap().italic {
        eprintln!("Skipping synthetic italic test: Microsoft YaHei has a real italic face");
        return;
    }
    for (ch, sideways) in [("中", false), ("A", true)] {
        let mut layer = TextLayer::new([200., 20.], run(ch));
        layer.runs[0].font = "Microsoft YaHei".into();
        layer.runs[0].size = 68.;
        let regular = render(&layer, (512, 512));
        let carets = caret_positions(&layer);
        layer.runs[0].italic = true;
        assert_ne!(regular, render(&layer, (512, 512)));
        assert_eq!(carets, caret_positions(&layer));
        let horizontal = ink_bounds(&layer, None);
        layer.vertical = true;
        let vertical = ink_bounds(&layer, None);
        let (width, height) = (horizontal[2] - horizontal[0], horizontal[3] - horizontal[1]);
        let (width, height) = if sideways {
            (height, width)
        } else {
            (width, height)
        };
        assert!((vertical[2] - vertical[0] - width).abs() <= 1);
        assert!((vertical[3] - vertical[1] - height).abs() <= 1);
    }
}

#[test]
fn text_fallback_requests_real_styles_when_available() {
    if installed("Arial").is_none() || installed("Microsoft YaHei").is_none() {
        return;
    }
    for (ch, bold, italic) in [('A', true, true), ('中', true, false)] {
        let Some(face) = fonts::fallback(ch, bold, italic) else {
            eprintln!("Skipping styled fallback assertion: no face covers {ch}");
            continue;
        };
        // Match the fallback's actual family to the index, independently of
        // which preferred family is installed on this system.
        let family = fonts::index()
            .iter()
            .find(|e| {
                e.bold == face.bold
                    && e.italic == face.italic
                    && std::fs::read(&e.path).is_ok_and(|b| b == face.font.as_slice())
            })
            .unwrap();
        if fonts::index()
            .iter()
            .any(|e| e.name == family.name && e.bold == bold && e.italic == italic)
        {
            assert_eq!((face.bold, face.italic), (bold, italic));
        }
        let mut layer = TextLayer::new([20., 20.], run(&ch.to_string()));
        layer.runs[0].font = "No such installed family".into();
        layer.runs[0].bold = bold;
        layer.runs[0].italic = italic;
        let extra = if bold && !face.bold { 40. / 34. } else { 0. };
        close(
            caret_positions(&layer)[1][0][0] - 20.,
            f64::from(face.font.as_scaled(40.).h_advance(face.font.glyph_id(ch)) + extra),
        );
    }
}

#[test]
fn text_resample_normalizes_y_rounds_sizes_and_rejects_invalid_results() {
    let mut layer = TextLayer::new([3.25, -0.], run("A"));
    layer.matrix = [1., 0.5, -3., 4.];
    layer.runs[0].size = 24.125;
    layer.extra = to_bytes(&layer);
    let next = layer.resampled(2., 3.).unwrap();
    let length = 180f64.sqrt();
    assert_eq!(next.origin, [6.5, -0.]);
    assert_eq!(
        next.matrix,
        [2. / length, 1.5 / length, -6. / length, 12. / length]
    );
    assert_eq!(
        next.runs[0].size,
        (24.125 * length / 5. * 100.).round() as f32 / 100.
    );
    assert_eq!(next.extra, layer.extra);
    assert_eq!(parse(&to_bytes(&next)).unwrap().runs, next.runs);
    for (sx, sy) in [
        (0., 1.),
        (-1., 1.),
        (1., f64::NAN),
        (f64::INFINITY, 1.),
        (1e-6, 1e-6),
        (100., 100.),
    ] {
        assert!(layer.resampled(sx, sy).is_none());
    }
    layer.matrix = [1., 0., 0., 0.];
    assert!(layer.resampled(1., 1.).is_none());
    layer.matrix = [1., 0., 0., 1.];
    for size in [0.01, 1000.] {
        layer.runs[0].size = size;
        assert_eq!(layer.resampled(1., 1.).unwrap().runs[0].size, size);
    }
    layer.runs[0].size = 24.125;
    assert_eq!(layer.resampled(1., 1.).unwrap().runs[0].size, 24.13);
}

#[test]
fn text_hint_flag_lives_in_the_block_header() {
    let mut layer = TextLayer::new([3., 4.], run("Hint"));
    assert!(!layer.hinted());
    layer.set_hinted(true);
    assert!(layer.hinted());
    let bytes = to_bytes(&layer);
    assert_eq!(
        &bytes[20..24],
        &[0, 1, 1, 100],
        "flags: vertical, hint, 1, 100"
    );
    let mut parsed = parse(&bytes).unwrap();
    assert!(parsed.hinted() && !parsed.vertical);
    // Content and placement edits keep the flag.
    parsed.runs[0].text = "Changed".into();
    parsed.vertical = true;
    let again = parse(&to_bytes(&parsed)).unwrap();
    assert!(again.hinted() && again.vertical);
    assert_eq!(again.plain_text(), "Changed");
    parsed.set_hinted(false);
    assert_eq!(to_bytes(&parsed)[21], 0);
    // An imported block with the flag set reads as hinted.
    let mut imported = fixture(false);
    imported[21] = 1;
    assert!(parse(&imported).unwrap().hinted());
}

/// With hinting enabled, SAI 2 uses GDI outlines at the rounded size,
/// integer advances and a translation rounded to whole pixels.
#[cfg(windows)]
#[test]
fn text_hinted_glyphs_use_rounded_gdi_metrics_and_whole_pixels() {
    if installed("Arial").is_none() {
        return;
    }
    let font = gdi::Font::new("Arial", false, false, false, 40).unwrap();
    assert!(font.ascent.fract() == 0. && font.descent.fract() == 0.);
    assert!(
        (font.ascent + font.descent - 40.).abs() <= 1.,
        "cell height"
    );
    let h = font.glyph('H').unwrap();
    assert!(h.advance > 0. && h.advance.fract() == 0.);
    let outline = h.outline.unwrap();
    // Hinted stems: vertical edges of "H" sit on whole pixels.
    let mut stems = 0;
    for curve in &outline.curves {
        if let ab_glyph::OutlineCurve::Line(a, b) = curve
            && a.x == b.x
        {
            assert_eq!(a.x.fract(), 0., "stem edge at {}", a.x);
            stems += 1;
        }
    }
    assert!(stems >= 4);
    let space = font.glyph(' ').unwrap();
    assert!(space.outline.is_none() && space.advance > 0.);

    let mut layer = TextLayer::new([10.3, 20.7], run("Hello"));
    layer.runs[0].size = 40.4;
    let plain = render(&layer, (256, 128));
    layer.set_hinted(true);
    let hinted = render(&layer, (256, 128));
    assert_ne!(plain, hinted, "the flag changes the raster");
    for caret in caret_positions(&layer) {
        for [x, y] in caret {
            assert_eq!((x.fract(), y.fract()), (0., 0.), "caret at {x},{y}");
        }
    }
    assert_eq!(caret_positions(&layer)[0][0], [10., 21.]);
    // Vertical hinted text turns every @-face outline clockwise.
    layer.vertical = true;
    assert!(bounds(&layer).is_some());
    assert_ne!(render(&layer, (256, 256)), hinted);
}

#[test]
fn text_hint_edit_is_one_undoable_step() {
    use crate::{Command, Document, Editor, command::Outcome};
    let mut ed = Editor::new(Document::new(240, 80, None).unwrap());
    let Outcome::LayerAdded { layer } = ed
        .apply(Command::AddTextLayer {
            name: None,
            above: None,
            parent: None,
            x: 10.4,
            y: 10.6,
            text: "Hello".into(),
            font: "Arial".into(),
            size: 30.5,
            color: Color::BLACK,
            bold: false,
            italic: false,
            vertical: false,
        })
        .unwrap()
    else {
        panic!("text layer")
    };
    let before = ed.document().render_rgba8();
    let set = |on| Command::SetText {
        layer,
        runs: None,
        text: None,
        font: None,
        size: None,
        color: None,
        bold: None,
        italic: None,
        vertical: None,
        hinted: Some(on),
        x: None,
        y: None,
    };
    ed.apply(set(true)).unwrap();
    let text = |ed: &Editor| ed.document().layer(layer).unwrap().text.clone().unwrap();
    assert!(text(&ed).hinted());
    assert_eq!(text(&ed).runs.len(), 1, "never flattens or restyles");
    if cfg!(windows) && installed("Arial").is_some() {
        assert_ne!(ed.document().render_rgba8(), before);
    }
    ed.undo().unwrap();
    assert!(!text(&ed).hinted());
    assert_eq!(ed.document().render_rgba8(), before);
    ed.redo().unwrap();
    assert!(text(&ed).hinted());
    let json = serde_json::to_value(set(false)).unwrap();
    assert_eq!(json["hinted"], false);
    let omitted: Command =
        serde_json::from_value(serde_json::json!({"op":"set_text","layer":layer})).unwrap();
    assert!(matches!(omitted, Command::SetText { hinted: None, .. }));
}

/// The font index reads only a few tables of each file; it must list the
/// same faces with the same names and styles as parsing the whole file.
#[test]
fn partial_font_reads_index_like_whole_files() {
    let key = |e: &fonts::Entry| (e.name.clone(), e.path.clone(), e.index, e.bold, e.italic);
    let mut checked = 0;
    for path in fonts::files() {
        let Ok(whole) = std::fs::read(&path) else {
            continue;
        };
        let partial = fonts::index_bytes(&path).expect("readable font file");
        let a: Vec<_> = fonts::entries_of(&path, &whole).iter().map(key).collect();
        let b: Vec<_> = fonts::entries_of(&path, &partial).iter().map(key).collect();
        assert_eq!(a, b, "{}", path.display());
        checked += a.len();
    }
    eprintln!("{checked} faces compared");
}
