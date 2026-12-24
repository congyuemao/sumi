//! Damaged files through every public reader. See `fault/mod.rs` for how to
//! repeat a single case. The case counts are small so that the suite stays
//! quick; a real hunt sets `SUMI_FAULT_CASES` to some thousands. The first
//! cases are the same ones whatever the count.

mod fault;

use fault::docs::{self, PsdFile, PsdRecord};
use fault::{TempDir, meter};
use sumi_format::BitmapFormat;

#[global_allocator]
static METER: meter::Metered = meter::Metered;

/// Larger canvases (a damaged width or height) only get the cheap checks.
const FULL_CHECK_PIXELS: u64 = 600_000;

fn check(loaded: sumi_format::Result<sumi_format::Loaded>, full: bool) {
    if let Ok(loaded) = loaded {
        let doc = &loaded.doc;
        let pixels = u64::from(doc.width) * u64::from(doc.height);
        fault::exercise(doc, full && pixels <= FULL_CHECK_PIXELS);
    }
}

fn sweep_file(
    name: &str,
    cases: u64,
    file: &[u8],
    layout: &fault::Layout,
    peak_limit: usize,
    read: impl Fn(&[u8], bool),
) {
    let _one = meter::exclusive();
    let mut most = (0, String::new());
    fault::sweep(name, cases, |rng, what| {
        let (faults, bytes) = fault::damage(rng, file, layout);
        what.clone_from(&faults);
        let full = rng.below(25) == 0;
        let ((), peak) = meter::peak_of(|| read(&bytes, full));
        if peak > most.0 {
            most = (peak, faults);
        }
        assert!(peak <= peak_limit, "{} MiB used", peak >> 20);
    });
    println!("{name}: at most {} MiB ({})", most.0 >> 20, most.1);
}

fn sai2(name: &str, doc: &sumi_core::Document, cases: u64) {
    let file = sumi_format::save_bytes(doc).unwrap();
    check(sumi_format::load_bytes(&file), true);
    let layout = docs::sai2_layout(&file);
    sweep_file(name, cases, &file, &layout, 1 << 30, |bytes, full| {
        check(sumi_format::load_bytes(bytes), full);
        let _ = sumi_format::read_flattened(bytes);
    });
}

#[test]
fn sai2_plain() {
    sai2("sai2_plain", &docs::plain(), 100);
}

#[test]
fn sai2_everything() {
    sai2("sai2_everything", &docs::everything(), 60);
}

fn psd(name: &str, doc: &sumi_core::Document, big: bool, cases: u64) {
    let (file, _) = sumi_format::psd_bytes(doc, big).unwrap();
    check(sumi_format::load_psd_bytes(&file), true);
    let layout = docs::psd_layout(&file);
    sweep_file(name, cases, &file, &layout, 3 << 30, |bytes, full| {
        check(sumi_format::load_psd_bytes(bytes), full);
        let _ = sumi_format::psd::decode_composite(bytes);
    });
}

#[test]
fn psd_plain() {
    psd("psd_plain", &docs::plain(), false, 100);
}

#[test]
fn psb_plain() {
    psd("psb_plain", &docs::plain(), true, 100);
}

/// The variants other programs write; sumi's writer only makes 8-bit RGB RLE.
#[test]
fn psd_from_other_programs() {
    for (i, (depth, gray, compression)) in [
        (8, false, 0),
        (8, true, 1),
        (8, false, 2),
        (8, false, 3),
        (16, false, 0),
        (16, true, 1),
        (16, false, 2),
        (16, false, 3),
    ]
    .into_iter()
    .enumerate()
    {
        let mut masked = PsdRecord::layer([2, -3, 12, 20]);
        masked.mask = Some(([1, 1, 9, 9], 0));
        let file = PsdFile {
            size: (30, 20),
            depth,
            gray,
            compression,
            records: vec![
                PsdRecord::section(3),
                masked,
                PsdRecord::section(1),
                PsdRecord::layer([0, 0, 20, 30]),
            ],
        }
        .bytes();
        let loaded = sumi_format::load_psd_bytes(&file).unwrap();
        assert_eq!(loaded.doc.walk().len(), 3);
        let name = format!("psd_other_{i}");
        sweep_file(
            &name,
            60,
            &file,
            &docs::psd_layout(&file),
            3 << 30,
            |b, full| {
                check(sumi_format::load_psd_bytes(b), full);
                let _ = sumi_format::psd::decode_composite(b);
            },
        );
    }
}

fn picture() -> (Vec<u8>, u32, u32) {
    let doc = docs::plain();
    (doc.render_rgba8(), doc.width, doc.height)
}

#[test]
fn png() {
    let any = fault::Layout {
        fields: Vec::new(),
        big_endian: true,
    };
    for (color, depths) in [
        (0u8, &[1u8, 2, 4, 8, 16][..]),
        (2, &[8, 16]),
        (3, &[1, 2, 4, 8]),
        (4, &[8, 16]),
        (6, &[8, 16]),
    ] {
        for &depth in depths {
            let file = docs::png(color, depth);
            let (w, h, _) = sumi_core::io::decode_image(&file).unwrap();
            assert_eq!((w, h), (21, 13));
            let name = format!("png {color}/{depth}");
            let read = |b: &[u8], _: bool| {
                let mut b = b.to_vec();
                let _ = sumi_core::io::decode_image(&b);
                docs::fix_png(&mut b);
                if let Ok((w, h, px)) = sumi_core::io::decode_image(&b) {
                    assert_eq!(px.len(), w as usize * h as usize * 4);
                }
            };
            sweep_file(&name, 37, &file, &any, 3 << 30, read);
        }
    }
}

#[test]
fn jpeg() {
    use sumi_format::Subsampling::*;
    let (rgba, w, h) = picture();
    for sampling in [Yuv444, Yuv420, Yuv422, Yuv440] {
        let file = sumi_format::encode_jpeg_pixels(
            &rgba,
            (w, h),
            sumi_core::Color::WHITE,
            2_000_000,
            80,
            sampling,
        )
        .unwrap();
        let (dw, dh, _) = sumi_core::io::decode_jpeg(&file).unwrap();
        assert_eq!((dw, dh), (w, h));
        let layout = fault::Layout {
            fields: (0..file.len().min(700)).collect(),
            big_endian: true,
        };
        sweep_file(
            &format!("jpeg {sampling:?}"),
            200,
            &file,
            &layout,
            3 << 30,
            |b, _| {
                if let Ok((w, h, px)) = sumi_core::io::decode_jpeg(b) {
                    assert_eq!(px.len(), w as usize * h as usize * 4);
                }
            },
        );
    }
}

#[test]
fn bitmaps() {
    let dir = TempDir::new("bitmaps");
    let doc = docs::plain();
    for format in [BitmapFormat::Bmp, BitmapFormat::Tga] {
        for alpha in [false, true] {
            let path = dir.0.join(format!("a.{}", format.extension()));
            format.export(&doc, &path, Some(alpha)).unwrap();
            let file = std::fs::read(&path).unwrap();
            let layout = fault::Layout {
                fields: (0..138).collect(),
                big_endian: false,
            };
            let name = format!("{format:?} alpha {alpha}");
            sweep_file(&name, 37, &file, &layout, 3 << 30, |b, full| {
                if let Ok((w, h, px)) = format.decode(b) {
                    assert_eq!(px.len(), w as usize * h as usize * 4);
                    if px.len() < 1 << 20 {
                        std::fs::write(&path, b).unwrap();
                        check(format.load(&path), full);
                    }
                }
            });
        }
    }
}

/// The encrypted containers check every page, so from outside most damage is
/// caught by a checksum; the unit tests inside the crate damage the contents
/// before they are encrypted.
#[test]
fn encrypted_containers_from_outside() {
    let dir = TempDir::new("containers");
    let sai = include_bytes!("data/sai1-import.sai");
    let any = fault::Layout::default();
    let path = dir.0.join("a.sai");
    sweep_file("sai1 outside", 37, sai, &any, 1 << 30, |b, full| {
        check(sumi_format::load_sai1_bytes(b), full);
        std::fs::write(&path, b).unwrap();
        let _ = sumi_format::read_sai1_thumbnail(&path);
    });
    let ssd = include_bytes!("fixtures/preview-settings2.ssd");
    let path = dir.0.join("a.ssd");
    sweep_file("ssd outside", 37, ssd, &any, 64 << 20, |b, _| {
        std::fs::write(&path, b).unwrap();
        let _ = sumi_format::ssd::read(&path);
    });
}

/// `jssf` only exists inside a `.sai2`: the thumbnail of a canvas of 512 px
/// or more.
#[test]
fn sai2_thumbnails() {
    let dir = TempDir::new("thumbnails");
    let path = dir.0.join("a.sai2");
    let mut doc = sumi_core::Document::new(520, 60, None).unwrap();
    for x in 0..500 {
        doc.layers[0].set_pixel(x, x % 60, [0.5, 0.25, 0.0, 0.5]);
    }
    let file = sumi_format::save_bytes(&doc).unwrap();
    let mut layout = docs::sai2_layout(&file);
    // The first entries are the preview blocks: aim at their streams too.
    let start = u32::from_le_bytes(file[72..76].try_into().unwrap()) as usize;
    layout.fields.retain(|&f| f < 200);
    layout.fields.extend(start..start + 900);
    sweep_file("sai2 thumbnail", 75, &file, &layout, 1 << 30, |b, _| {
        std::fs::write(&path, b).unwrap();
        if let Ok((w, h, px)) = sumi_format::read_sai2_thumbnail(&path) {
            assert_eq!(px.len(), w as usize * h as usize * 4);
        }
    });
}
