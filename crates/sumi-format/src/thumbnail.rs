//! SAI2 viewer preview, adapted from GrazySAI (`paint-formats/src/preview.rs`,
//! commit 0dece6f, MIT License, Copyright (c) 2026 grazyping).
//! The 2024 SAI 2 viewer checks the `thum` header for `jssf`, falling back
//! to the flattened `intg`. Neither preview needs layer records or layer pixels.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::container::{MAGIC, MAX_SAI_SIDE, MAX_TOC_ENTRIES, u32_at};
use crate::{Result, bad, jssf, pixels};

/// Read only the table and preview blocks of a SAI2 file. Returns straight RGBA8
/// and the preview dimensions, which may differ from the canvas dimensions.
pub fn read_sai2_thumbnail(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    read_preview(&mut file, len)
}

fn read_preview(file: &mut (impl Read + Seek), len: u64) -> Result<(u32, u32, Vec<u8>)> {
    let mut head = [0u8; 64];
    file.read_exact(&mut head)?;
    if &head[..16] != MAGIC {
        return Err(bad("invalid SAI2 preview signature"));
    }
    let (w, h) = (u32_at(&head, 0x14)?, u32_at(&head, 0x18)?);
    if !(1..=MAX_SAI_SIDE).contains(&w) || !(1..=MAX_SAI_SIDE).contains(&h) {
        return Err(bad("invalid SAI2 canvas dimensions"));
    }
    let count = u32_at(&head, 0x20)?;
    let table_end = 64 + u64::from(count) * 16;
    if count as usize > MAX_TOC_ENTRIES || table_end > len {
        return Err(bad("invalid SAI2 preview table"));
    }
    let mut table = vec![0; count as usize * 16];
    file.read_exact(&mut table)?;
    let entries = table.as_chunks::<16>().0;
    let offset = |entry: &[u8; 16]| u64::from_le_bytes(entry[8..].try_into().unwrap());
    let mut block = |tag: &[u8; 4], limit: u64| -> Result<Vec<u8>> {
        let start = entries
            .iter()
            .find(|e| &e[..4] == tag)
            .map(offset)
            .ok_or_else(|| bad("preview block is missing"))?;
        if !(table_end..len).contains(&start) {
            return Err(bad("invalid preview block offset"));
        }
        let end = entries
            .iter()
            .map(offset)
            .filter(|&v| v > start && v < len)
            .min()
            .unwrap_or(len);
        if end - start > limit {
            return Err(bad("preview block exceeds its byte budget"));
        }
        file.seek(SeekFrom::Start(start))?;
        let mut data = vec![0; (end - start) as usize];
        file.read_exact(&mut data)?;
        Ok(data)
    };
    if let Ok(data) = block(b"thum", 8 << 20)
        && data.get(8..12) == Some(b"jssf")
        && let Some(stream) = data.get(12..)
        && let Some(dims) = stream.first_chunk::<4>()
    {
        let tw = u32::from(u16::from_le_bytes([dims[0], dims[1]]));
        let th = u32::from(u16::from_le_bytes([dims[2], dims[3]]));
        if tw == u32_at(&data, 0)?
            && th == u32_at(&data, 4)?
            && tw.max(th) <= 1024
            && let Some((w, h, rgb)) = jssf::decode(stream)
        {
            let rgba = rgb
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect();
            return Ok((w, h, rgba));
        }
    }
    // Small canvases normally omit thum. Limit both the compressed and the
    // decoded data before reading intg on behalf of a directory listing.
    if u64::from(w) * u64::from(h) > 16 * 1024 * 1024 {
        return Err(bad("canvas exceeds the flattened preview budget"));
    }
    let data = block(b"intg", 64 << 20)?;
    let planes = if head[0x11] & 15 == 0 { 4 } else { 3 };
    Ok((w, h, pixels::decode_intg(&data, w, h, planes)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use sumi_core::{Color, Document};

    #[test]
    fn uses_embedded_thumbnail_without_reading_other_blocks() {
        let doc = Document::new(512, 14, Some(Color::WHITE)).unwrap();
        let file = crate::save_bytes(&doc).unwrap();
        let full_len = file.len() as u64;
        let info = crate::container::parse(&file).unwrap();
        let thum = info.entries.iter().find(|e| &e.tag == b"thum").unwrap();
        // Reads beyond thum now return EOF although the table describes the original file.
        let (w, h, px) =
            read_preview(&mut Cursor::new(&file[..thum.offset + thum.len]), full_len).unwrap();
        assert_eq!((w, h), (256, 7));
        assert!(px.iter().all(|&c| c >= 254));
    }

    #[test]
    fn missing_or_unreadable_thumbnail_uses_the_saved_composite() {
        for width in [7, 512] {
            let doc = Document::new(width, 3, None).unwrap();
            let mut file = crate::save_bytes(&doc).unwrap();
            let info = crate::container::parse(&file).unwrap();
            if let Some(t) = info.entries.iter().find(|e| &e.tag == b"thum") {
                file[t.offset + 12..t.offset + 16].fill(0xff);
            }
            let (w, h, px) = read_preview(&mut Cursor::new(&file), file.len() as u64).unwrap();
            assert_eq!((w, h), (width, 3));
            assert_eq!(px, doc.render_rgba8());
        }
    }

    #[test]
    fn rejects_invalid_table_and_excessive_fallback_before_decoding() {
        let mut file = crate::save_bytes(&Document::new(1, 1, None).unwrap()).unwrap();
        file[0x14..0x18].copy_from_slice(&100_000u32.to_le_bytes());
        file[0x18..0x1c].copy_from_slice(&100_000u32.to_le_bytes());
        assert!(
            read_preview(&mut Cursor::new(&file), file.len() as u64)
                .unwrap_err()
                .to_string()
                .contains("budget")
        );
        file[0x20..0x24].fill(0xff);
        assert!(
            read_preview(&mut Cursor::new(&file), file.len() as u64)
                .unwrap_err()
                .to_string()
                .contains("table")
        );
    }
}
