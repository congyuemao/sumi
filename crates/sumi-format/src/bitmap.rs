//! Flattened BMP and TGA readers and writers, ported from GrazySAI
//! (`crates/paint-core/src/io.rs`, commit 0dece6ff075471c662c1aaf62d67ff750df37fc9),
//! MIT License, Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md.

use crate::{Error, Result};
use std::{
    io::{self, Write},
    path::Path,
};
use sumi_core::{Color, Document, document::MAX_SIDE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitmapFormat {
    Bmp,
    Tga,
}

impl BitmapFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Bmp => "bmp",
            Self::Tga => "tga",
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        [Self::Bmp, Self::Tga]
            .into_iter()
            .find(|format| ext.eq_ignore_ascii_case(format.extension()))
    }

    pub fn decode(self, data: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
        match self {
            Self::Bmp => decode_bmp(data),
            Self::Tga => decode_tga(data),
        }
    }

    pub fn load(self, path: &Path) -> Result<crate::Loaded> {
        let data = std::fs::read(path)?;
        let (w, h, rgba) = self.decode(&data)?;
        let mut doc = Document::new(w, h, None).map_err(|e| Error::Unsupported(e.to_string()))?;
        if self == Self::Bmp && u32::from_le_bytes(field(&data, 14)?) >= 40 {
            let x = i32::from_le_bytes(field(&data, 38)?);
            let y = i32::from_le_bytes(field(&data, 42)?);
            // The document has one print resolution. Use the horizontal density.
            if x > 0
                && y > 0
                && let Ok(resolution) = u32::try_from((i64::from(x) * 65536 + 50) / 100)
            {
                doc.resolution = resolution;
            }
        }
        drop(data);
        // Conversion uses the same core workers and straight-alpha
        // rounding as PasteImage. A decoder worker must not unwind past
        // the file reader, even when the input came from outside sumi.
        let tiles = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sumi_core::io::rgba8_tiles(&doc, (0, 0), (w, h), &rgba)
        }))
        .map_err(|_| invalid())?
        .map_err(|e| Error::Unsupported(e.to_string()))?;
        let layer = &mut doc.layers[0];
        if let Some(name) = path.file_stem() {
            layer.props.name = name.to_string_lossy().into_owned();
        }
        layer.tiles = tiles;
        Ok(crate::Loaded {
            doc,
            warnings: Vec::new(),
        })
    }

    /// SAI 2 chooses 32 bits for a transparent
    /// canvas, 24 otherwise. sumi also allows an explicit override.
    pub fn export(self, doc: &Document, path: &Path, alpha: Option<bool>) -> Result<()> {
        if self == Self::Tga && doc.width.max(doc.height) > u32::from(u16::MAX) {
            return Err(sumi_core::Notice::FormatTooLarge {
                format: "TARGA",
                max: u32::from(u16::MAX),
            }
            .into());
        }
        if doc.width.min(doc.height) == 0
            || (self == Self::Bmp && doc.width.max(doc.height) > MAX_SIDE)
        {
            return Err(Error::Unsupported("invalid bitmap dimensions".into()));
        }
        let alpha = alpha.unwrap_or(doc.background.is_none());
        crate::write_atomic(path, |file| self.write(doc, alpha, file))
    }

    pub(crate) fn write(self, doc: &Document, alpha: bool, mut out: impl Write) -> io::Result<()> {
        let (w, h) = (doc.width, doc.height);
        let channels = if alpha { 4 } else { 3 };
        let stride = match self {
            Self::Bmp => {
                let stride = (w * channels).next_multiple_of(4);
                let dib: u32 = if alpha { 108 } else { 40 };
                // SAI also repeats the RGB masks in the gap before the bits.
                let offset = 14 + dib + if alpha { 12 } else { 0 };
                let file_size = stride
                    .checked_mul(h)
                    .and_then(|size| size.checked_add(offset))
                    .ok_or_else(|| io::Error::other(sumi_core::Notice::BmpTooLarge))?;
                let size = file_size - offset;
                // SAI 2 multiplies dots/cm by 100 and rounds to whole pixels per metre.
                // Unconfirmed: the tie rule at exactly half a pixel/metre.
                // sumi rounds that case upward using integer arithmetic.
                let ppm = ((u64::from(doc.resolution) * 100 + 32768) / 65536) as u32;
                let mut head = Vec::with_capacity(offset as usize);
                head.extend(b"BM");
                for v in [offset + size, 0, offset, dib, w, h] {
                    head.extend(v.to_le_bytes());
                }
                head.extend(1u16.to_le_bytes());
                head.extend(((channels * 8) as u16).to_le_bytes());
                for v in [if alpha { 3 } else { 0 }, size, ppm, ppm, 0, 0] {
                    head.extend(v.to_le_bytes());
                }
                if alpha {
                    let rgb_masks = [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff];
                    for mask in rgb_masks.into_iter().chain([0xff00_0000]) {
                        head.extend(mask.to_le_bytes());
                    }
                    head.resize(122, 0);
                    for mask in rgb_masks {
                        head.extend(mask.to_le_bytes());
                    }
                }
                out.write_all(&head)?;
                stride
            }
            Self::Tga => {
                // SAI uses type 2 (uncompressed true color), bottom-left origin.
                let mut head = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
                head.extend((w as u16).to_le_bytes());
                head.extend((h as u16).to_le_bytes());
                head.extend([(channels * 8) as u8, if alpha { 8 } else { 0 }]);
                out.write_all(&head)?;
                w * channels
            }
        };
        let matte = doc.background.unwrap_or(Color::WHITE).0;
        let mut row = Vec::with_capacity(stride as usize);
        for (top, bottom) in sumi_core::io::render_bands(w, h).rev() {
            let band = doc.render_region_rgba8([0, top, w, bottom]);
            for src in band.chunks_exact(w as usize * 4).rev() {
                row.clear();
                for &[r, g, b, a] in src.as_chunks::<4>().0 {
                    if alpha {
                        row.extend([b, g, r, a]);
                    } else {
                        let blend = |v: u8, bg: u8| {
                            ((u32::from(v) * u32::from(a)
                                + u32::from(bg) * u32::from(255 - a)
                                + 127)
                                / 255) as u8
                        };
                        row.extend([blend(b, matte[2]), blend(g, matte[1]), blend(r, matte[0])]);
                    }
                }
                row.resize(stride as usize, 0);
                out.write_all(&row)?;
            }
        }
        Ok(())
    }
}

fn invalid() -> Error {
    Error::Unsupported("invalid, truncated or unsupported bitmap".into())
}

fn field<const N: usize>(data: &[u8], pos: usize) -> Result<[u8; N]> {
    data.get(pos..pos + N)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(invalid)
}

/// GrazySAI row traversal, with dimensions and all source rows validated
/// before allocating RGBA. Bounds also keep the stride arithmetic in range.
fn decode_rows(
    data: &[u8],
    size: (u32, u32),
    channels: usize,
    stride: usize,
    top: bool,
    right: bool,
    pixel: impl Fn(&[u8]) -> [u8; 4],
) -> Result<(u32, u32, Vec<u8>)> {
    let (w, h) = size;
    if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
        return Err(invalid());
    }
    if u64::from(w) * u64::from(h) > sumi_core::io::MAX_IMAGE_PIXELS as u64 {
        return Err(sumi_core::Notice::OutOfMemory(sumi_core::notice::Memory::BitmapDecode).into());
    }
    let rows = data
        .get(..stride.checked_mul(h as usize).ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    let mut out = vec![0; w as usize * h as usize * 4];
    for (y, row) in rows.chunks_exact(stride).enumerate() {
        let dy = if top { y } else { h as usize - 1 - y };
        for (x, p) in row.chunks_exact(channels).take(w as usize).enumerate() {
            let dx = if right { w as usize - 1 - x } else { x };
            let i = (dy * w as usize + dx) * 4;
            out[i..i + 4].copy_from_slice(&pixel(p));
        }
    }
    Ok((w, h, out))
}

fn decode_bmp(data: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let word = |i| field(data, i).map(u16::from_le_bytes);
    let long = |i| field(data, i).map(u32::from_le_bytes);
    if data.get(..2) != Some(b"BM") {
        return Err(invalid());
    }
    let offset = long(10)? as usize;
    let dib = long(14)?;
    let (w, h, top, planes, bits, compression) = match dib {
        12 => (
            u32::from(word(18)?),
            u32::from(word(20)?),
            false,
            word(22)?,
            word(24)?,
            0,
        ),
        40 | 52 | 56 | 108 | 124 => {
            let height = long(22)? as i32;
            (
                long(18)?,
                height.unsigned_abs(),
                height < 0,
                word(26)?,
                word(28)?,
                long(30)?,
            )
        }
        _ => return Err(invalid()),
    };
    if planes != 1 || w > MAX_SIDE || !matches!((bits, compression), (24 | 32, 0) | (32, 3 | 6)) {
        return Err(invalid());
    }
    let mut masks = [0xff0000, 0xff00, 0xff, 0];
    let mut header_end = 14 + dib as usize;
    if compression != 0 {
        let count = if dib >= 56 || compression == 6 { 4 } else { 3 };
        header_end = header_end.max(54 + count * 4);
        let mut used = 0;
        for (i, mask) in masks[..count].iter_mut().enumerate() {
            *mask = long(54 + i * 4)?;
            if *mask == 0 && i == 3 {
                continue;
            }
            if *mask == 0 || used & *mask != 0 {
                return Err(invalid());
            }
            let bits = *mask >> mask.trailing_zeros();
            if bits & bits.wrapping_add(1) != 0 {
                return Err(invalid());
            }
            used |= *mask;
        }
    }
    if offset < header_end {
        return Err(invalid());
    }
    let channels = usize::from(bits / 8);
    decode_rows(
        data.get(offset..).ok_or_else(invalid)?,
        (w, h),
        channels,
        (w as usize * channels).next_multiple_of(4),
        top,
        false,
        |p| {
            if compression == 0 {
                return [p[2], p[1], p[0], 255];
            }
            let v = u32::from_le_bytes(p.try_into().unwrap());
            masks.map(|m| {
                if m == 0 {
                    255
                } else {
                    let max = u64::from(m >> m.trailing_zeros());
                    ((u64::from((v & m) >> m.trailing_zeros()) * 255 + max / 2) / max) as u8
                }
            })
        },
    )
}

fn decode_tga(data: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let head: [u8; 18] = field(data, 0)?;
    // SAI 2 accepts only type 2 TGA images. For 32-bit pixels, eight attribute bits signal alpha.
    if head[1] != 0 || head[2] != 2 || !matches!(head[16], 24 | 32) || head[17] & 0xc0 != 0 {
        return Err(invalid());
    }
    let w = u32::from(u16::from_le_bytes(field(data, 12)?));
    let h = u32::from(u16::from_le_bytes(field(data, 14)?));
    let channels = usize::from(head[16] / 8);
    let alpha = channels == 4 && head[17] & 15 == 8;
    decode_rows(
        data.get(18 + usize::from(head[0])..).ok_or_else(invalid)?,
        (w, h),
        channels,
        w as usize * channels,
        head[17] & 32 != 0,
        head[17] & 16 != 0,
        |p| [p[2], p[1], p[0], if alpha { p[3] } else { 255 }],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_core::texture::Texture;

    #[test]
    fn targa_u16_edges_and_atomic_rejection() {
        let path = std::env::temp_dir().join(format!("sumi-tga-edge-{}.tga", std::process::id()));
        for (w, h) in [(65535, 1), (1, 65535)] {
            let doc = Document::new(w, h, None).unwrap();
            BitmapFormat::Tga.export(&doc, &path, None).unwrap();
            let file = std::fs::read(&path).unwrap();
            assert_eq!(&file[12..14], &(w as u16).to_le_bytes());
            assert_eq!(&file[14..16], &(h as u16).to_le_bytes());
            assert_eq!(file.len(), 18 + 65535 * 4);
        }
        std::fs::write(&path, b"original").unwrap();
        for (w, h) in [(65536, 1), (1, 65536)] {
            let doc = Document::new(w, h, None).unwrap();
            let err = BitmapFormat::Tga.export(&doc, &path, None).unwrap_err();
            assert!(
                err.to_string()
                    .contains("A TARGA image can be at most 65535 pixels")
            );
            assert_eq!(std::fs::read(&path).unwrap(), b"original");
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn bmp_rejects_overflowing_file_size_before_writing_header() {
        let mut doc = Document::new(1, 1, None).unwrap();
        (doc.width, doc.height) = (100_000, 100_000);
        let mut buffer = Vec::new();
        let err = BitmapFormat::Bmp
            .write(&doc, true, &mut buffer)
            .unwrap_err();
        assert!(err.to_string().contains("32-bit size field"));
        assert!(buffer.is_empty());
    }

    /// Read the two uncompressed layouts independently of the writer.
    fn decode(bytes: &[u8]) -> (u32, u32, Vec<[u8; 4]>) {
        let word = |i| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap());
        let long = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let bmp = bytes.starts_with(b"BM");
        let (w, h, bits, offset, top_down) = if bmp {
            assert_eq!(long(2) as usize, bytes.len());
            let height = long(22) as i32;
            let bits = word(28);
            assert_eq!(long(30), if bits == 32 { 3 } else { 0 });
            if bits == 32 {
                assert_eq!(
                    [long(54), long(58), long(62), long(66)],
                    [0xff0000, 0xff00, 0xff, 0xff000000]
                );
            }
            (
                long(18),
                height.unsigned_abs(),
                bits,
                long(10) as usize,
                height < 0,
            )
        } else {
            assert_eq!(&bytes[..3], &[0, 0, 2]);
            assert_eq!(bytes[17] & 15, bytes[16] - 24);
            (
                u32::from(word(12)),
                u32::from(word(14)),
                u16::from(bytes[16]),
                18,
                bytes[17] & 32 != 0,
            )
        };
        let channels = usize::from(bits / 8);
        let row = w as usize * channels;
        let stride = if bmp { row.next_multiple_of(4) } else { row };
        assert_eq!(bytes.len(), offset + stride * h as usize);
        let mut pixels = Vec::new();
        for y in 0..h {
            let src = if top_down { y } else { h - 1 - y };
            let start = offset + src as usize * stride;
            for p in bytes[start..start + row].chunks_exact(channels) {
                pixels.push([p[2], p[1], p[0], p.get(3).copied().unwrap_or(255)]);
            }
        }
        (w, h, pixels)
    }

    #[test]
    fn core_header_and_tga_orientation_and_limits() {
        let mut bmp = vec![0; 30];
        bmp[..2].copy_from_slice(b"BM");
        bmp[10] = 26;
        bmp[14] = 12;
        bmp[18] = 1;
        bmp[20] = 1;
        bmp[22] = 1;
        bmp[24] = 24;
        bmp[26..29].copy_from_slice(&[3, 2, 1]);
        assert_eq!(decode_bmp(&bmp).unwrap().2, [1, 2, 3, 255]);
        bmp[18..20].copy_from_slice(&65535u16.to_le_bytes());
        assert!(decode_bmp(&bmp).is_err());
        let mut tga = [
            0u8, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0, 24, 0x30, 3, 2, 1, 6, 5, 4,
        ];
        assert_eq!(decode_tga(&tga).unwrap().2, [4, 5, 6, 255, 1, 2, 3, 255]);
        tga[2] = 10;
        assert!(decode_tga(&tga).is_err());
    }

    #[test]
    fn loaded_bitmap_tiles_match_setting_each_pixel() {
        let mut doc = Document::new(533, 261, None).unwrap();
        for y in 0..261 {
            for x in 256..533 {
                let a = ((x + y) % 256) as f32 / 255.;
                doc.layers[0].set_pixel(x, y, [0.5 * a, 0.3 * a, a, a]);
            }
        }
        let dir = std::env::temp_dir().join(format!("sumi-bitmap-load-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for fmt in [BitmapFormat::Bmp, BitmapFormat::Tga] {
            let path = dir.join(format!("image.{}", fmt.extension()));
            fmt.export(&doc, &path, Some(true)).unwrap();
            let (w, h, rgba) = fmt.decode(&std::fs::read(&path).unwrap()).unwrap();
            let mut old = Document::new(w, h, None).unwrap();
            for (i, &[r, g, b, a]) in rgba.as_chunks::<4>().0.iter().enumerate() {
                if a != 0 {
                    let a = f32::from(a) / 255.;
                    let c = |v: u8| f32::from(v) / 255. * a;
                    old.layers[0].set_pixel(
                        (i as u32 % w) as i32,
                        (i as u32 / w) as i32,
                        [c(r), c(g), c(b), a],
                    );
                }
            }
            let new = fmt.load(&path).unwrap().doc;
            assert!(new.layers[0].tiles == old.layers[0].tiles);
            assert_eq!(new.layers[0].tiles.len(), 4);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn roundtrip_depth_padding_dpi_and_matte() {
        for (w, h) in [(1, 1), (3, 5), (5, 3), (2, 3), (4, 1)] {
            for bg in [None, Some(Color([30, 70, 10]))] {
                let mut doc = Document::new(w, h, bg).unwrap();
                doc.resolution = 123 * 65536 + 32768;
                for y in 0..h {
                    for x in 0..w {
                        let a = [0., 0.5, 1.][((x + y) % 3) as usize];
                        doc.layers[0].set_pixel(
                            x as i32,
                            y as i32,
                            [
                                a * x as f32 / w as f32,
                                a * 0.75,
                                a * y as f32 / h as f32,
                                a,
                            ],
                        );
                    }
                }
                let src = doc.render_rgba8();
                for format in [BitmapFormat::Bmp, BitmapFormat::Tga] {
                    for alpha in [false, true] {
                        let mut bytes = Vec::new();
                        format.write(&doc, alpha, &mut bytes).unwrap();
                        let (width, height, pixels) = decode(&bytes);
                        assert_eq!((width, height), (w, h));
                        assert_eq!(format.decode(&bytes).unwrap(), (w, h, pixels.concat()));
                        assert!(format.decode(&bytes[..bytes.len() - 1]).is_err());
                        for (p, &[r, g, b, a]) in pixels.iter().zip(src.as_chunks::<4>().0) {
                            let matte = |v| {
                                (255. + (f64::from(v) - 255.) * f64::from(a) / 255.).round() as u8
                            };
                            assert_eq!(
                                *p,
                                if alpha {
                                    [r, g, b, a]
                                } else {
                                    [matte(r), matte(g), matte(b), 255]
                                }
                            );
                        }
                        if format == BitmapFormat::Bmp {
                            assert_eq!(&bytes[38..46], &12350u32.to_le_bytes().repeat(2));
                            let gray = Texture::from_bmp(&bytes).unwrap();
                            assert_eq!((gray.width, gray.height), (w as usize, h as usize));
                            for (&v, p) in gray.gray.iter().zip(&pixels) {
                                assert_eq!(
                                    u32::from(v),
                                    (77 * u32::from(p[0])
                                        + 150 * u32::from(p[1])
                                        + 29 * u32::from(p[2])
                                        + 128)
                                        / 256
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
