//! Baseline sequential JFIF encoder. Tables are the examples in ITU-T T.81 Annex K.

use std::path::Path;
use sumi_core::{Color, Document};

use crate::{Error, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Subsampling {
    #[default]
    Yuv444,
    Yuv420,
    Yuv422,
    Yuv440,
}

impl Subsampling {
    pub fn axes(self) -> (bool, bool) {
        (
            matches!(self, Self::Yuv422 | Self::Yuv420),
            matches!(self, Self::Yuv440 | Self::Yuv420),
        )
    }
    pub fn from_axes(horizontal: bool, vertical: bool) -> Self {
        match (horizontal, vertical) {
            (false, false) => Self::Yuv444,
            (true, false) => Self::Yuv422,
            (false, true) => Self::Yuv440,
            (true, true) => Self::Yuv420,
        }
    }
}

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];
const LUMA_Q: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const CHROMA_Q: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

const DC_LUMA: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_CHROMA: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_VALUES: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_LUMA: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
const AC_CHROMA: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119];
const AC_LUMA_VALUES: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];
const AC_CHROMA_VALUES: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

type Code = (u16, u8);
type Huffman = [Code; 256];

fn segment(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    out.extend([0xff, marker]);
    out.extend(((payload.len() + 2) as u16).to_be_bytes());
    out.extend(payload);
}

fn huffman(out: &mut Vec<u8>, id: u8, counts: &[u8; 16], symbols: &[u8]) -> Huffman {
    let mut payload = vec![id];
    payload.extend(counts);
    payload.extend(symbols);
    segment(out, 0xc4, &payload);
    let mut table = [(0, 0); 256];
    let mut code = 0u32;
    let mut symbols = symbols.iter();
    for (depth, &count) in counts.iter().enumerate() {
        for &symbol in symbols.by_ref().take(usize::from(count)) {
            table[usize::from(symbol)] = (code as u16, depth as u8 + 1);
            code += 1;
        }
        code <<= 1;
    }
    table
}

struct Bits<'a> {
    out: &'a mut Vec<u8>,
    bits: u32,
    count: u8,
}

impl Bits<'_> {
    fn write(&mut self, (value, width): Code) {
        self.bits = (self.bits << width) | u32::from(value);
        self.count += width;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.bits >> self.count) as u8;
            self.out.push(byte);
            if byte == 0xff {
                self.out.push(0);
            }
        }
    }

    fn coefficient(&mut self, table: &Huffman, zeros: usize, v: i16) {
        let width = v.unsigned_abs().ilog2() as u8 + 1;
        self.write(table[zeros * 16 + usize::from(width)]);
        let magnitude = if v < 0 { v - 1 } else { v } as u16 & ((1 << width) - 1);
        self.write((magnitude, width));
    }
}

struct Transform {
    basis: [[f32; 8]; 8],
    quant: [[u8; 64]; 2],
    dc: [Huffman; 2],
    ac: [Huffman; 2],
}

impl Transform {
    fn block(&self, src: &[f32; 64], previous: &mut i16, table: usize, bits: &mut Bits<'_>) {
        let mut rows = [[0.0f32; 8]; 8];
        for (row, samples) in rows.iter_mut().zip(src.as_chunks::<8>().0) {
            for (coeff, basis) in row.iter_mut().zip(&self.basis) {
                *coeff = samples.iter().zip(basis).map(|(s, b)| s * b).sum();
            }
        }
        let coefficient = |i: usize| {
            let sum: f32 = rows
                .iter()
                .zip(self.basis[i / 8])
                .map(|(row, b)| row[i % 8] * b)
                .sum();
            (sum / f32::from(self.quant[table][i])).round() as i16
        };
        let dc = coefficient(0);
        let diff = dc - *previous;
        *previous = dc;
        if diff == 0 {
            bits.write(self.dc[table][0]);
        } else {
            bits.coefficient(&self.dc[table], 0, diff);
        }
        let mut zeros = 0;
        for &i in &ZIGZAG[1..] {
            let v = coefficient(i);
            if v == 0 {
                zeros += 1;
                continue;
            }
            while zeros >= 16 {
                bits.write(self.ac[table][0xf0]);
                zeros -= 16;
            }
            bits.coefficient(&self.ac[table], zeros, v);
            zeros = 0;
        }
        if zeros != 0 {
            bits.write(self.ac[table][0]);
        }
    }
}

fn dimensions(w: u32, h: u32) -> Result<(u16, u16)> {
    if w.max(h) > u32::from(u16::MAX) {
        return Err(sumi_core::Notice::FormatTooLarge {
            format: "JPEG",
            max: u32::from(u16::MAX),
        }
        .into());
    }
    if w.min(h) == 0 {
        return Err(Error::Unsupported(
            "JPEG dimensions must be positive".into(),
        ));
    }
    Ok((w as u16, h as u16))
}

// The dialog uses the same encoder on an MCU-aligned crop at original resolution.
pub fn encode_pixels(
    rgba: &[u8],
    (w, h): (u32, u32),
    background: Color,
    resolution: u32,
    quality: u8,
    sampling: Subsampling,
) -> Result<Vec<u8>> {
    let size = dimensions(w, h)?;
    if rgba.len() as u64 != u64::from(w) * u64::from(h) * 4 {
        return Err(Error::Unsupported("invalid JPEG pixel buffer".into()));
    }
    let mut bytes = Vec::new();
    encode_rows(
        &mut bytes,
        size,
        background,
        resolution,
        quality,
        sampling,
        |top, bottom| {
            let stride = w as usize * 4;
            std::borrow::Cow::Borrowed(&rgba[top * stride..bottom * stride])
        },
    )?;
    Ok(bytes)
}

fn encode_rows<'a>(
    mut dest: impl std::io::Write,
    (width, height): (u16, u16),
    background: Color,
    resolution: u32,
    quality: u8,
    sampling: Subsampling,
    rows: impl Fn(usize, usize) -> std::borrow::Cow<'a, [u8]>,
) -> Result<()> {
    if !(1..=100).contains(&quality) {
        return Err(Error::Unsupported("JPEG quality must be in 1..=100".into()));
    }
    let dpi = (f64::from(resolution) * 2.54 / 65536.0)
        .round()
        .clamp(1.0, 65535.0) as u16;
    let mut out = vec![0xff, 0xd8];
    let mut jfif = b"JFIF\0\x01\x01\x01".to_vec();
    jfif.extend(dpi.to_be_bytes());
    jfif.extend(dpi.to_be_bytes());
    jfif.extend([0, 0]);
    segment(&mut out, 0xe0, &jfif);

    let quality = u32::from(quality);
    let scale = if quality < 50 {
        5000 / quality
    } else {
        200 - 2 * quality
    };
    let quant = [LUMA_Q, CHROMA_Q]
        .map(|q| q.map(|v| ((u32::from(v) * scale + 50) / 100).clamp(1, 255) as u8));
    for (id, q) in quant.iter().enumerate() {
        let mut payload = vec![id as u8];
        payload.extend(ZIGZAG.map(|i| q[i]));
        segment(&mut out, 0xdb, &payload);
    }
    let (horizontal, vertical) = sampling.axes();
    let (fx, fy) = (1 + usize::from(horizontal), 1 + usize::from(vertical));
    let mut frame = vec![8];
    frame.extend(height.to_be_bytes());
    frame.extend(width.to_be_bytes());
    frame.extend([3, 1, ((fx << 4) | fy) as u8, 0, 2, 0x11, 1, 3, 0x11, 1]);
    segment(&mut out, 0xc0, &frame);
    let transform = Transform {
        basis: std::array::from_fn(|k| {
            std::array::from_fn(|n| {
                let scale = if k == 0 {
                    0.5 * std::f32::consts::FRAC_1_SQRT_2
                } else {
                    0.5
                };
                scale * (((2 * n + 1) * k) as f32 * std::f32::consts::PI / 16.0).cos()
            })
        }),
        quant,
        dc: [
            huffman(&mut out, 0, &DC_LUMA, &DC_VALUES),
            huffman(&mut out, 1, &DC_CHROMA, &DC_VALUES),
        ],
        ac: [
            huffman(&mut out, 0x10, &AC_LUMA, &AC_LUMA_VALUES),
            huffman(&mut out, 0x11, &AC_CHROMA, &AC_CHROMA_VALUES),
        ],
    };
    segment(&mut out, 0xda, &[3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0]);
    let mut bits = Bits {
        out: &mut out,
        bits: 0,
        count: 0,
    };
    let mut previous = [0i16; 3];
    let bg = background.0.map(f32::from);
    let (w, h) = (usize::from(width), usize::from(height));
    // Keep MCU rows together. A strip is at most 256 rows or 8 MiB.
    let strip_height = (2 * 1024 * 1024 / w).clamp(16, 256) / 16 * 16;
    let mut rgba = std::borrow::Cow::Borrowed(&[][..]);
    for y0 in (0..h).step_by(8 * fy) {
        let top = y0 / strip_height * strip_height;
        if top == y0 {
            rgba = rows(top, (top + strip_height).min(h));
        }
        for x0 in (0..w).step_by(8 * fx) {
            let mut chroma = [[0.0; 64]; 2];
            for by in 0..fy {
                for bx in 0..fx {
                    let mut luma = [0.0; 64];
                    for (i, y_sample) in luma.iter_mut().enumerate() {
                        let (x, y) = (bx * 8 + i % 8, by * 8 + i / 8);
                        let offset = (((y0 + y).min(h - 1) - top) * w + (x0 + x).min(w - 1)) * 4;
                        let p = &rgba[offset..offset + 4];
                        let alpha = f32::from(p[3]) / 255.0;
                        let [r, g, b]: [f32; 3] =
                            std::array::from_fn(|c| bg[c] + (f32::from(p[c]) - bg[c]) * alpha);
                        *y_sample = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                        let j = (y / fy) * 8 + x / fx;
                        chroma[0][j] += (-0.168736 * r - 0.331264 * g + 0.5 * b) / (fx * fy) as f32;
                        chroma[1][j] += (0.5 * r - 0.418688 * g - 0.081312 * b) / (fx * fy) as f32;
                    }
                    transform.block(&luma, &mut previous[0], 0, &mut bits);
                }
            }
            for (plane, dc) in chroma.iter().zip(&mut previous[1..]) {
                transform.block(plane, dc, 1, &mut bits);
            }
        }
        dest.write_all(bits.out)?;
        bits.out.clear();
    }
    let pad = (8 - bits.count) % 8;
    bits.write(((1 << pad) - 1, pad));
    out.extend([0xff, 0xd9]);
    dest.write_all(&out)?;
    Ok(())
}

/// Flatten the document over its background (white for a transparent canvas)
/// and replace the destination once the complete JPEG has been written.
pub fn export_jpeg(
    doc: &Document,
    path: &Path,
    quality: u8,
    subsampling: Subsampling,
) -> Result<()> {
    dimensions(doc.width, doc.height)?; // before a temporary file is made
    crate::write_atomic_result(path, |file| write(doc, file, quality, subsampling))
}

/// [`export_jpeg`] to any destination.
pub(crate) fn write(
    doc: &Document,
    out: impl std::io::Write,
    quality: u8,
    subsampling: Subsampling,
) -> Result<()> {
    encode_rows(
        out,
        dimensions(doc.width, doc.height)?,
        doc.background.unwrap_or(Color::WHITE),
        doc.resolution,
        quality,
        subsampling,
        |top, bottom| {
            doc.render_region_rgba8([0, top as u32, doc.width, bottom as u32])
                .into()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_core::io::decode_image;

    #[test]
    fn jpeg_u16_edges_and_atomic_rejection() {
        let path = std::env::temp_dir().join(format!("sumi-jpeg-edge-{}.jpg", std::process::id()));
        for (w, h) in [(65535, 1), (1, 65535)] {
            let doc = Document::new(w, h, None).unwrap();
            export_jpeg(&doc, &path, 75, Subsampling::Yuv444).unwrap();
            let file = std::fs::read(&path).unwrap();
            let sof = file.windows(2).position(|s| s == [0xff, 0xc0]).unwrap();
            assert_eq!(&file[sof + 5..sof + 7], &(h as u16).to_be_bytes());
            assert_eq!(&file[sof + 7..sof + 9], &(w as u16).to_be_bytes());
        }
        std::fs::write(&path, b"original").unwrap();
        for (w, h) in [(65536, 1), (1, 65536)] {
            let doc = Document::new(w, h, None).unwrap();
            let err = export_jpeg(&doc, &path, 75, Subsampling::Yuv444).unwrap_err();
            assert!(
                err.to_string()
                    .contains("A JPEG image can be at most 65535 pixels")
            );
            assert_eq!(std::fs::read(&path).unwrap(), b"original");
        }
        std::fs::remove_file(path).unwrap();
    }

    fn encode(doc: &Document, quality: u8, sampling: Subsampling) -> Result<Vec<u8>> {
        dimensions(doc.width, doc.height)?;
        encode_pixels(
            &doc.render_rgba8(),
            (doc.width, doc.height),
            doc.background.unwrap_or(Color::WHITE),
            doc.resolution,
            quality,
            sampling,
        )
    }

    fn roundtrip(doc: &Document, quality: u8, sampling: Subsampling) -> (Vec<u8>, usize) {
        let data = encode(doc, quality, sampling).unwrap();
        let (w, h, rgba) = decode_image(&data).unwrap();
        assert_eq!((w, h), (doc.width, doc.height));
        (rgba, data.len())
    }

    #[test]
    fn gradient_quality_and_size() {
        let mut doc = Document::new(139, 83, None).unwrap();
        for y in 0..83 {
            for x in 0..139 {
                let r = x as f32 / 138.0;
                let b = y as f32 / 82.0;
                doc.layers[0].set_pixel(x, y, [r, (r + b) * 0.5, b, 1.0]);
            }
        }
        let src = doc.render_rgba8();
        for sampling in [
            Subsampling::Yuv444,
            Subsampling::Yuv422,
            Subsampling::Yuv440,
            Subsampling::Yuv420,
        ] {
            let mut last = 0;
            for quality in [1, 25, 50, 75, 90, 100] {
                let (pixels, len) = roundtrip(&doc, quality, sampling);
                assert!(len > last, "{sampling:?} Q{quality}: {len} <= {last}");
                last = len;
                let error: f64 = src
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(pixels.as_chunks::<4>().0.iter())
                    .flat_map(|(a, b)| {
                        (0..3).map(move |c| (f64::from(a[c]) - f64::from(b[c])).powi(2))
                    })
                    .sum();
                let psnr = 10.0
                    * (255.0_f64.powi(2) * f64::from(doc.width * doc.height * 3) / error).log10();
                if quality == 50 || quality == 90 {
                    eprintln!("{sampling:?} Q{quality}: {psnr:.2} dB, {len} bytes");
                    assert!(psnr >= if quality == 50 { 30.0 } else { 38.0 });
                }
            }
        }
    }

    #[test]
    fn matte_color_one_pixel_and_jfif_density() {
        for (w, h, bg, paint, want) in [
            (1, 1, None, [0.0; 4], [255, 255, 255]),
            (
                17,
                9,
                Some(Color([0, 0, 200])),
                [0.5, 0.0, 0.0, 0.5],
                [128, 0, 100],
            ),
            (9, 15, None, [0.0, 0.0, 0.5, 0.5], [128, 128, 255]),
            (8, 8, None, [0.25, 0.5, 0.75, 1.0], [64, 128, 191]),
        ] {
            let mut doc = Document::new(w, h, bg).unwrap();
            doc.resolution = (300.0_f64 / 2.54 * 65536.0).round() as u32;
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    doc.layers[0].set_pixel(x, y, paint);
                }
            }
            for mode in [
                Subsampling::Yuv444,
                Subsampling::Yuv422,
                Subsampling::Yuv440,
                Subsampling::Yuv420,
            ] {
                let data = encode(&doc, 95, mode).unwrap();
                assert_eq!(&data[6..11], b"JFIF\0");
                assert_eq!(&data[13..18], &[1, 1, 44, 1, 44]);
                let (dw, dh, pixels) = decode_image(&data).unwrap();
                assert_eq!((dw, dh), (w, h));
                for pixel in pixels.as_chunks::<4>().0.iter() {
                    assert!(
                        (0..3).all(|c| pixel[c].abs_diff(want[c]) <= 2),
                        "{pixel:?} vs {want:?}"
                    );
                    assert_eq!(pixel[3], 255);
                }
            }
            for quality in [0, 101] {
                assert!(encode(&doc, quality, Subsampling::default()).is_err());
            }
        }
    }
}
