//! Writing `.sai2`: the reverse of reading. The layout follows the files SAI
//! itself writes: header, table of contents, thumbnail `thum` (canvases from
//! 512 px), flattened image `intg`, layer records `layr` top to bottom, then
//! layer pixels `lpix`, then layer masks `mpix`. Folders are `fold` records
//! (no pixels) in front of their children with depth + 1; a pass-through
//! folder has the blend tag `pass`. A mask is an `lmsk` block in its layer's
//! record (with the `mpix` id, the canvas area and its flags) plus the
//! `mpix` block; a switched-off mask also gets sumi's `smsk` block.
//!
//! Ported from GrazySAI (`crates/paint-formats/src/sai2_write.rs`, commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9), MIT License, Copyright (c) 2026
//! grazyping; see THIRD-PARTY-NOTICES.md.
//!
//! The layout follows GrazySAI. Header fields 0x24, 0x38 and 0x3C store
//! the current layer id, custom background color and layer effect color
//! tag respectively. Every layer’s
//! area is the whole canvas in 32 px blocks. SAI rejects layers outside the
//! allowed bounds with an error. Layer ids start at 2, and the order number
//! in `layr` counts bottom to top from 1. Names and file blocks are padded to
//! multiples of 4 bytes.

use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::io::Cursor;
use std::io::{self, Seek, SeekFrom, Write};

use sumi_core::document::{MAX_DEPTH, MAX_LAYERS, check_canvas_size};
use sumi_core::selection::Mask;
use sumi_core::tile::{TILE, TileKey, tile_key};
use sumi_core::{BlendMode, Document, Layer, RawBlock};

use crate::container::{self, Entry, LPIX_RECT_TAG, MAGIC, SUMI_MASK_TAG};
use crate::jssf;
use crate::pixels::{BLOCK, BLOCK_LEN, SAI_ONE, SaiPx};
use crate::{Error, Result};

const B: usize = BLOCK as usize;
const MAX_ZERO_RUN: u32 = 135;

/// The file's blend tag for a mode (the reverse of `read::blend_from_tag`).
pub(crate) fn blend_tag(mode: BlendMode) -> &'static [u8; 4] {
    mode.sai_tag()
}

/// Writes bits from the least significant to the most significant.
pub(crate) struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    acc: u64,
    have: u32,
}

impl<'a> BitWriter<'a> {
    pub(crate) fn new(out: &'a mut Vec<u8>) -> Self {
        Self {
            out,
            acc: 0,
            have: 0,
        }
    }

    // Every code fits in 32 bits. Flush a word at a time and keep fewer
    // than 32 bits, even when a code straddles a word boundary.
    #[inline]
    fn put(&mut self, value: u32, n: u32) {
        debug_assert!(n <= 32 && u64::from(value) < (1u64 << n));
        self.acc |= u64::from(value) << self.have;
        self.have += n;
        if self.have >= 32 {
            self.out.extend_from_slice(&(self.acc as u32).to_le_bytes());
            self.acc >>= 32;
            self.have -= 32;
        }
    }

    #[inline]
    fn zeros(&mut self, count: u32) {
        if count >= 8 {
            // Nine-bit code 15 followed by a seven-bit excess length.
            self.put(0x180 | ((count - 8) << 9), 16);
        } else if count != 0 {
            // One two-bit code 0 per zero, least significant bit first.
            let n = count * 2;
            self.put(0x5555 & ((1 << n) - 1), n);
        }
    }

    pub(crate) fn finish(self) {
        let remaining = self.have.div_ceil(8) as usize;
        self.out
            .extend_from_slice(&self.acc.to_le_bytes()[..remaining]);
    }
}

/// Encode the residuals of one channel (the codes `decode_residuals` reads).
pub(crate) fn encode_plane(w: &mut BitWriter<'_>, values: impl Iterator<Item = i32>) {
    let mut zeros = 0;
    for r in values {
        if r == 0 {
            zeros += 1;
            if zeros == MAX_ZERO_RUN {
                w.zeros(zeros);
                zeros = 0;
            }
            continue;
        }
        w.zeros(zeros);
        zeros = 0;
        let m = r.unsigned_abs() + 1;
        let k = 31 - m.leading_zeros(); // 2^k ≤ m < 2^(k+1)
        // k/2 zeros, a one, the low bit of k, then k low magnitude
        // bits and one sign bit. Pack them as one LSB-first code.
        let prefix = (1 | ((k & 1) << 1)) << (k / 2);
        let payload = (m - (1 << k)) | (u32::from(r < 0) << k);
        let shift = k / 2 + 2;
        w.put(prefix | (payload << shift), shift + k + 1);
    }
    w.zeros(zeros);
}

/// Write a compressed record directly into the row and backfill its length.
fn compressed(row: &mut Vec<u8>, bx: usize, write: impl FnOnce(&mut BitWriter<'_>)) {
    row.extend([0xFF, 0xA0 | (bx & 0x0F) as u8, 0, 0]);
    let start = row.len();
    let mut w = BitWriter::new(row);
    write(&mut w);
    w.finish();
    let size = (row.len() - start) as u16;
    row[start - 2..start].copy_from_slice(&size.to_le_bytes());
}

/// Residuals of a 32×32 block (BGRA, 0..=0x4000, color at most alpha).
fn block_residuals(px: &[SaiPx], res: &mut [[i32; 4]]) {
    for y in 0..B {
        let mut left = [0u16; 4];
        let mut up_left = [0u16; 4];
        for x in 0..B {
            let up = if y == 0 {
                [0u16; 4]
            } else {
                px[(y - 1) * B + x]
            };
            let v = px[y * B + x];
            res[y * B + x] = std::array::from_fn(|c| {
                let predicted = left[c]
                    .wrapping_add(up[c])
                    .saturating_sub(up_left[c])
                    .min(SAI_ONE);
                i32::from(v[c]) - i32::from(predicted)
            });
            left = v;
            up_left = up;
        }
    }
}

/// A stored sumi pixel (RGBA, 0x8000 = 1.0) as a file pixel (BGRA,
/// 0x4000), rounding half up. Rounding is monotone, so color stays at most
/// alpha.
fn stored_to_sai(p: [u16; 4]) -> SaiPx {
    let f = |v: u16| v.div_ceil(2);
    [f(p[2]), f(p[1]), f(p[0]), f(p[3])]
}

/// The `lpix` block of a layer over `bw`×`bh` blocks from the canvas's top
/// left corner.
#[cfg(test)]
pub(crate) fn encode_lpix(layer: &Layer, bw: usize, bh: usize) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    write_rows(&mut out, bw, bh, layer.tiles.keys(), |by| {
        lpix_row(layer, bw, by)
    })
    .unwrap();
    out.into_inner()
}

/// Skip records for `run` empty blocks ending before column `bx_end`: at most
/// 65536 blocks per record; the marker carries the first skipped column.
fn flush_empty(row: &mut Vec<u8>, run: &mut usize, bx_end: usize) {
    while *run > 0 {
        let n = (*run).min(65536);
        let start = bx_end - *run;
        row.extend([0xFF, (start & 0x0F) as u8]);
        row.extend(((n - 1) as u16).to_le_bytes());
        *run -= n;
    }
}

/// Block row `by` of a layer. A 32×32 block lies inside one sumi tile: where
/// there is no tile the block is empty without looking at pixels.
fn lpix_row(layer: &Layer, bw: usize, by: usize) -> Vec<u8> {
    let mut row = Vec::new();
    let mut empty_run = 0usize;
    let mut px = vec![[0u16; 4]; BLOCK_LEN];
    let mut res = Vec::new();
    for bx in 0..bw {
        let (gx, gy) = ((bx * B) as i32, (by * B) as i32);
        let Some(tile) = layer.tiles.get(&tile_key(gx, gy)) else {
            empty_run += 1;
            continue;
        };
        let (ox, oy) = (
            gx.rem_euclid(TILE as i32) as usize,
            gy.rem_euclid(TILE as i32) as usize,
        );
        // Compare the raw rows first. Most blocks of a base color or
        // empty margin can skip all 1024 conversions. Distinct stored
        // colors may still round to one SAI color, checked below.
        let src = &tile.raw().as_chunks::<TILE>().0[oy..oy + B];
        let first = src[0][ox];
        let constant = [first; B];
        if src.iter().all(|r| r[ox..ox + B] == constant) {
            if first[3] == 0 {
                empty_run += 1;
            } else {
                flush_empty(&mut row, &mut empty_run, bx);
                write_solid(&mut row, bx, stored_to_sai(first));
            }
            continue;
        }
        let mut any = false;
        for (y, line) in src.iter().enumerate() {
            for (x, p) in line[ox..ox + B].iter().enumerate() {
                let v = stored_to_sai(*p);
                any |= v[3] != 0;
                px[y * B + x] = v;
            }
        }
        if !any {
            empty_run += 1;
            continue;
        }
        flush_empty(&mut row, &mut empty_run, bx);
        if px.iter().all(|p| *p == px[0]) {
            write_solid(&mut row, bx, px[0]);
        } else {
            res.resize(BLOCK_LEN, [0; 4]);
            block_residuals(&px, &mut res);
            compressed(&mut row, bx, |w| {
                for c in 0..4 {
                    encode_plane(w, res.iter().map(|r| r[c]));
                }
            });
        }
    }
    flush_empty(&mut row, &mut empty_run, bw);
    row.extend([0xFF, 0xF0 | (bw & 0x0F) as u8]);
    row
}

fn write_solid(row: &mut Vec<u8>, bx: usize, pixel: SaiPx) {
    row.extend([0xFF, 0x50 | (bx & 0x0F) as u8]);
    for c in pixel {
        row.extend(c.to_le_bytes());
    }
}

/// A single block's pixel rows. Its column marker is written separately so
/// every empty block with the same extent shares the same compressed bytes.
fn intg_payload(rgba: &[u8], cols: usize, rows: usize, planes: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut above = vec![[0i32; 4]; cols];
    let mut residuals = vec![[0i32; 4]; cols];
    let mut previous = &[][..];
    for row in rgba.chunks_exact(cols * 4).take(rows) {
        // Identical scanlines predict perfectly, including at x=0.
        // Runs restart at each channel and never exceed 135 samples.
        if row == previous {
            let mut bits = BitWriter::new(&mut out);
            for _ in 0..planes {
                for _ in 0..cols as u32 / MAX_ZERO_RUN {
                    bits.zeros(MAX_ZERO_RUN);
                }
                bits.zeros(cols as u32 % MAX_ZERO_RUN);
            }
            bits.finish();
            continue;
        }
        previous = row;
        let mut left = [0i32; 4];
        let mut up_left = [0i32; 4];
        for (x, p) in row.as_chunks::<4>().0.iter().enumerate() {
            let value = [p[2], p[1], p[0], p[3]].map(i32::from);
            let up = above[x];
            for c in 0..planes {
                let predicted = (left[c] + up[c] - up_left[c]).clamp(0, 255);
                residuals[x][c] = value[c] - predicted;
            }
            left = value;
            up_left = up;
            above[x] = value;
        }
        let mut bits = BitWriter::new(&mut out);
        for c in 0..planes {
            encode_plane(&mut bits, residuals.iter().map(|r| r[c]));
        }
        bits.finish();
    }
    out
}

/// SAI reserves a u32 per block (or per layer block-row) and backpatches
/// its length after streaming the body. The directory holds only lengths.
fn write_dpcm(
    out: &mut (impl Write + Seek),
    count: usize,
    body: impl FnOnce(&mut dyn Write, &mut Vec<u32>) -> io::Result<()>,
) -> io::Result<()> {
    out.write_all(b"dpcm")?;
    let table = out.stream_position()?;
    out.seek(SeekFrom::Current((count * 4) as i64))?;
    let mut sizes = Vec::with_capacity(count);
    body(out, &mut sizes)?;
    debug_assert_eq!(sizes.len(), count);
    let end = out.stream_position()?;
    out.seek(SeekFrom::Start(table))?;
    for size in sizes {
        out.write_all(&size.to_le_bytes())?;
    }
    out.seek(SeekFrom::Start(end))?;
    Ok(())
}

fn write_rows<'a>(
    out: &mut (impl Write + Seek),
    cols: usize,
    rows: usize,
    keys: impl Iterator<Item = &'a TileKey>,
    row: impl Fn(usize) -> Vec<u8> + Sync,
) -> io::Result<()> {
    let occupied: HashSet<_> = keys.map(|k| k.1).collect();
    let mut empty = Vec::new();
    let mut skip = cols;
    flush_empty(&mut empty, &mut skip, cols);
    empty.extend([0xff, 0xf0 | (cols & 0xf) as u8]);
    // Batch only real jobs. Gaps may span thousands of block rows on
    // sparse layers. Keep streaming them in file order, with at most
    // two encoded rows per worker resident as before.
    let batch = crate::threads() * 2;
    let jobs: Vec<_> = (0..rows)
        .filter(|&y| occupied.contains(&((y * B / TILE) as i32)))
        .collect();
    write_dpcm(out, rows, |out, sizes| {
        let mut put = |bytes: &[u8]| {
            sizes.push(bytes.len() as u32);
            out.write_all(bytes)
        };
        let mut next = 0;
        for group in jobs.chunks(batch) {
            let encoded = crate::par_map(group.len(), |i| row(group[i]));
            for (&y, bytes) in group.iter().zip(encoded) {
                for _ in next..y {
                    put(&empty)?;
                }
                put(&bytes)?;
                next = y + 1;
            }
        }
        for _ in next..rows {
            put(&empty)?;
        }
        Ok(())
    })
}

// The thumbnail precedes the full-size composite in the file. Keep only
// a bounded amount of compressed data between the two blocks. For noisy
// images the rest is rendered row by row just as for a thumbnail-less file.
// The cache grows on demand. Even a few dozen noisy tiles exceeded
// 8 MiB with Vec spare capacity, forcing a second composite and encode.
const INTG_CACHE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Default)]
struct IntegratedCache {
    blocks: HashMap<TileKey, Box<[u8]>>,
    remaining: usize,
}

impl IntegratedCache {
    fn capture(&mut self, doc: &Document, planes: usize, keys: &[TileKey], tiles: &[Vec<u8>]) {
        for (keys, tiles) in keys.chunks(16).zip(tiles.chunks(16)) {
            if self.remaining == 0 {
                return;
            }
            let payloads = crate::par_map(keys.len(), |i| {
                let (cols, rows) = doc.tile_extent(keys[i]);
                intg_payload(&tiles[i], cols, rows, planes)
            });
            for (&key, payload) in keys.iter().zip(payloads) {
                if payload.len() > self.remaining {
                    self.remaining = 0;
                    return;
                }
                self.remaining -= payload.len();
                self.blocks.insert(key, payload.into_boxed_slice());
            }
        }
    }
}

fn write_intg(
    doc: &Document,
    planes: usize,
    mut cache: IntegratedCache,
    out: &mut (impl Write + Seek),
) -> io::Result<()> {
    let (bw, bh) = doc.tile_grid();
    let keys: HashSet<_> =
        sumi_core::io::content_keys_in_region(doc, [0, 0, doc.width, doc.height])
            .into_iter()
            .collect();
    let paper = doc.paper_rgba8();
    let mut empty = HashMap::new();
    write_dpcm(out, bw as usize * bh as usize, |out, sizes| {
        for by in 0..bh {
            let missing: Vec<_> = (0..bw)
                .map(|bx| (bx, by))
                .filter(|key| keys.contains(key) && !cache.blocks.contains_key(key))
                .collect();
            let rendered = crate::par_map(missing.len(), |i| {
                let key = missing[i];
                let (cols, rows) = doc.tile_extent(key);
                intg_payload(&doc.render_tile_rgba8(key, None), cols, rows, planes)
                    .into_boxed_slice()
            });
            cache.blocks.extend(missing.into_iter().zip(rendered));
            for bx in 0..bw {
                let key = (bx, by);
                let (cols, rows) = doc.tile_extent(key);
                let rendered = cache.blocks.remove(&key);
                let payload = rendered.as_deref().unwrap_or_else(|| {
                    empty.entry((cols, rows)).or_insert_with(|| {
                        intg_payload(&paper.repeat(cols * rows), cols, rows, planes)
                    })
                });
                sizes.push((2 + payload.len()) as u32);
                out.write_all(&[0xff, bx as u8])?;
                out.write_all(payload)?;
            }
            out.write_all(&[0xff, bw as u8])?;
        }
        Ok(())
    })
}

#[cfg(test)]
pub(crate) fn encode_intg(rgba: &[u8], w: usize, h: usize, planes: usize) -> Vec<u8> {
    tests::encode_intg_reference(rgba, w, h, planes)
}

/// One `layr` record.
pub(crate) struct Record<'a> {
    pub id: u32,
    pub order: u32,
    pub kind: [u8; 4],
    /// Area in 32 px blocks: left, top, width, height.
    pub rect: [i32; 4],
    pub blend: [u8; 4],
    /// 0..=100
    pub opacity: u32,
    pub depth: u8,
    /// Bytes 53 (locks), 54 (bit 0 visible, bit 7 selection source) and 55
    /// (bit 0 clipping, bit 6 folder open).
    pub flags: [u8; 3],
    pub name: &'a str,
    /// Nested blocks written before the name (SAI puts `ptex` there).
    pub before: Vec<([u8; 4], Vec<u8>)>,
    /// Nested blocks written after the name.
    pub extra: Vec<([u8; 4], Vec<u8>)>,
}

/// A name as UTF-16, at most 255 units (without splitting a surrogate pair).
fn name_units(name: &str) -> Vec<u16> {
    let mut units: Vec<u16> = name.encode_utf16().take(255).collect();
    if units.len() == 255 && (0xD800..0xDC00).contains(&units[254]) {
        units.pop();
    }
    units
}

impl Record<'_> {
    fn prefix(&self) -> Vec<u8> {
        let mut d = Vec::with_capacity(96);
        d.extend(b"layr");
        d.extend(self.id.to_le_bytes());
        d.extend(0u32.to_le_bytes());
        d.extend(self.order.to_le_bytes());
        d.extend(self.kind);
        d.extend([0u8; 8]);
        for v in self.rect {
            d.extend(v.to_le_bytes());
        }
        d.extend(self.blend);
        d.extend(self.opacity.to_le_bytes());
        d.push(self.depth);
        d.extend(self.flags);
        for (tag, body) in &self.before {
            d.extend(tag);
            d.extend((body.len() as u32).to_le_bytes());
            d.extend(body);
        }
        // name: u16 character count, UTF-16, padded to 4 bytes
        let units = name_units(self.name);
        let mut name = (units.len() as u16).to_le_bytes().to_vec();
        for u in units {
            name.extend(u.to_le_bytes());
        }
        while !name.len().is_multiple_of(4) {
            name.push(0);
        }
        d.extend(b"name");
        d.extend((name.len() as u32).to_le_bytes());
        d.extend(name);
        for (tag, body) in &self.extra {
            d.extend(tag);
            d.extend((body.len() as u32).to_le_bytes());
            d.extend(body);
        }
        d
    }

    #[cfg(test)]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = self.prefix();
        bytes.extend(0u32.to_le_bytes());
        bytes
    }
}

/// Header fields that are not derived from the blocks.
pub(crate) struct Header {
    pub width: u32,
    pub height: u32,
    pub bg_code: u8,
    pub bg_color: [u8; 3],
    pub top_id: u32,
    pub active_symmetry: u32,
    /// The active perspective grid's layer id (0x30), 0 for none.
    pub active_grid: u32,
    pub active_pers: u32,
    /// Header bytes 0x12, 0x13.
    pub flags: [u8; 2],
    /// Dots per centimetre × 65536.
    pub resolution: u32,
    pub effect_tag: [u8; 4],
}

/// Header, table of contents and the blocks (tag, id, data), each padded to 4 bytes.
fn header_bytes(h: &Header, count: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(MAGIC);
    // canvas flags: byte 1 is the background
    out.extend([0, h.bg_code, h.flags[0], h.flags[1]]);
    out.extend(h.width.to_le_bytes());
    out.extend(h.height.to_le_bytes());
    out.extend(h.resolution.to_le_bytes());
    out.extend((count as u32).to_le_bytes());
    out.extend(h.top_id.to_le_bytes());
    out.extend(h.active_pers.to_le_bytes());
    // 0x2C is a layer id of unknown use.
    out.extend([0u8; 4]);
    out.extend(h.active_grid.to_le_bytes());
    out.extend(h.active_symmetry.to_le_bytes());
    out.extend(h.bg_color);
    out.push(0xFF);
    out.extend(h.effect_tag); // Layer Effect Color
    out
}

#[cfg(test)]
pub(crate) fn assemble(h: &Header, blocks: &[([u8; 4], u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = header_bytes(h, blocks.len());
    let table_end = 64 + blocks.len() * 16;
    let mut offset = table_end as u64;
    let mut toc = Vec::with_capacity(blocks.len() * 16);
    let mut data = Vec::new();
    for (tag, id, body) in blocks {
        toc.extend(tag);
        toc.extend(id.to_le_bytes());
        toc.extend(offset.to_le_bytes());
        data.extend(body);
        while !data.len().is_multiple_of(4) {
            data.push(0);
        }
        offset = (table_end + data.len()) as u64;
    }
    out.extend(toc);
    out.extend(data);
    out
}

/// A mask value (0..=1, how much is hidden) as a file value (0..=0x4000).
/// The inverse of `v as f32 / 16384.0`.
fn to_sai_mask(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * f32::from(SAI_ONE)).round() as u16
}

/// The mask block `mpix` (one channel, 0..=0x4000) over `bw`×`bh` blocks
/// from the canvas corner. Empty blocks are skipped, the rest written as
/// pictures (as SAI does). Ported from GrazySAI's `encode_mpix`
/// (`sai2_write.rs`); a 32×32 block lies inside one sumi tile, so blocks
/// without a tile are empty without looking at values.
fn mpix_row(hide: &Mask, bw: usize, by: usize) -> Vec<u8> {
    let mut v = vec![0u16; BLOCK_LEN];
    let mut res = Vec::new();
    let mut row = Vec::new();
    let mut empty_run = 0usize;
    for bx in 0..bw {
        let (gx, gy) = ((bx * B) as i32, (by * B) as i32);
        let Some(tile) = hide.tile(tile_key(gx, gy)) else {
            empty_run += 1;
            continue;
        };
        let (ox, oy) = (
            gx.rem_euclid(TILE as i32) as usize,
            gy.rem_euclid(TILE as i32) as usize,
        );
        for y in 0..B {
            for x in 0..B {
                v[y * B + x] = to_sai_mask(tile[(oy + y) * TILE + ox + x]);
            }
        }
        if v.iter().all(|m| *m == 0) {
            empty_run += 1;
            continue;
        }
        flush_empty(&mut row, &mut empty_run, bx);
        res.resize(BLOCK_LEN, 0);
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
        compressed(&mut row, bx, |w| encode_plane(w, res.iter().copied()));
    }
    flush_empty(&mut row, &mut empty_run, bw);
    row.extend([0xFF, 0xF0 | (bw & 0x0F) as u8]);
    row
}

#[cfg(test)]
pub(crate) fn encode_mpix(hide: &Mask, bw: usize, bh: usize) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    write_rows(&mut out, bw, bh, hide.tiles.keys(), |by| {
        mpix_row(hide, bw, by)
    })
    .unwrap();
    out.into_inner()
}

/// A tag string as 4 bytes, padded with spaces.
fn tag_bytes(s: &str) -> [u8; 4] {
    let mut t = [b' '; 4];
    for (d, b) in t.iter_mut().zip(s.bytes()) {
        *d = b;
    }
    t
}

/// The `ptex` nested block: strength, scale, flag, name length and the
/// name in UTF-16, padded to 4 bytes (as SAI and GrazySAI write it).
fn paper_block(p: &sumi_core::PaperTexture) -> Vec<u8> {
    let units = name_units(&p.name);
    let mut body = Vec::new();
    for v in [p.strength, p.scale, p.flag, units.len() as u16] {
        body.extend(v.to_le_bytes());
    }
    for u in units {
        body.extend(u.to_le_bytes());
    }
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
    body
}

/// The layer tree top to bottom with nesting depths, as the file lists it
/// (a folder right before its children; GrazySAI's `flatten_tree`).
fn flatten_tree<'a>(layers: &'a [Layer], depth: usize, out: &mut Vec<(&'a Layer, usize)>) {
    for l in layers.iter().rev() {
        out.push((l, depth));
        flatten_tree(l.children(), depth + 1, out);
    }
}

fn layer_record(
    l: &Layer,
    depth: usize,
    layer_id: u32,
    order: u32,
    mask_id: Option<u32>,
    rect: [i32; 4],
    pixel_rect: [i32; 4],
) -> Vec<u8> {
    let mut before = Vec::new();
    if let Some(p) = &l.props.paper {
        before.push((*b"ptex", paper_block(p)));
    }
    let mut extra = Vec::new();
    if let Some(fr) = &l.props.fringe {
        let mut body = tag_bytes(&fr.kind).to_vec();
        body.extend(fr.width.to_le_bytes());
        body.extend(fr.strength.to_le_bytes());
        extra.push((*b"frng", body));
    }
    if let Some(b) = &l.props.binary {
        let mut body = b"cbin".to_vec();
        body.extend(b.threshold.to_le_bytes());
        body.extend(b.extra.to_le_bytes());
        extra.push((*b"ceff", body));
    }
    if let (Some(m), Some(mid)) = (&l.mask, mask_id) {
        let mut body = mid.to_le_bytes().to_vec();
        for v in rect {
            body.extend(v.to_le_bytes());
        }
        body.extend(m.flags);
        extra.push((*b"lmsk", body));
        if !m.enabled {
            extra.push((*SUMI_MASK_TAG, vec![0, 0, 0, 0]));
        }
    }
    let folder = l.is_folder();
    let p = &l.props;
    let bits = l.file_extra.bits;
    let flags = [
        p.locks.bits() | (bits[0] & 0x78),
        u8::from(p.visible) | (u8::from(p.selection_source) << 7) | (bits[1] & 0x7E),
        u8::from(p.clipping)
            | if folder && p.open { 0x40 } else { 0 }
            | (bits[2] & if folder { 0xBE } else { 0xFE }),
    ];
    let rec = Record {
        id: layer_id,
        order,
        kind: match (&l.foreign, folder) {
            (Some(f), _) => f.tag,
            (None, false) if l.pers.is_some() => *b"pers",
            (None, false) if l.symm.is_some() => *b"symm",
            (None, false) if l.grid.is_some() => *b"grid",
            (None, false) if l.text.is_some() => *b"text",
            (None, false) if l.linework.is_some() => match l.linework.as_ref().map(|w| w.kind) {
                Some(sumi_core::linework::LineworkKind::Shape) => *b"shap",
                _ => *b"liwk",
            },
            (None, true) => *b"fold",
            (None, false) => *b"norm",
        },
        rect: pixel_rect,
        blend: if folder && l.props.pass_through {
            *b"pass"
        } else {
            *blend_tag(l.props.blend)
        },
        opacity: (l.props.opacity.clamp(0.0, 1.0) * 100.0).round() as u32,
        depth: depth as u8,
        flags,
        name: &l.props.name,
        before,
        extra,
    };
    rec.prefix()
}

fn pixel_rect(layer: &Layer, canvas_rect: [i32; 4], size: [u32; 2]) -> Result<[i32; 4]> {
    let kept = layer
        .foreign
        .iter()
        .flat_map(|f| &f.blocks)
        .chain(&layer.file_extra.blocks);
    let mut pixels = kept.filter(|b| &b.tag == b"lpix").peekable();
    if pixels.peek().is_none() {
        return Ok(if layer.text.is_some() {
            [0; 4]
        } else {
            canvas_rect
        });
    }
    let mut rect = canvas_rect; // Old snapshots did not store an independent rectangle.
    if let Some(record) = layer
        .file_extra
        .blocks
        .iter()
        .find(|b| b.tag == LPIX_RECT_TAG)
    {
        let bytes: &[u8; 16] = record.data.as_ref().try_into().map_err(|_| {
            Error::from(sumi_core::Notice::keyed(
                "保留的图层像素矩形无效，未保存",
                "A kept layer's pixel rectangle is invalid; not saved",
                &[],
            ))
        })?;
        rect = std::array::from_fn(|i| {
            i32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
        });
    }
    for block in pixels {
        let entry = Entry {
            tag: block.tag,
            id: layer.id,
            offset: 0,
            len: block.data.len(),
        };
        crate::read::visit_lpix(
            &mut io::Cursor::new(&block.data[..]),
            &entry,
            rect,
            size,
            |_, _, _| {},
        )
        .map_err(|e| match e {
            Error::Unsupported(_) | Error::Notice(_) => plane_too_large(&layer.props.name, false),
            _ => Error::from(sumi_core::Notice::keyed(
                "图层“{layer}”的像素块与矩形不一致，未保存：{error}",
                "Layer “{layer}”: its pixel blocks do not match its rectangle; not saved: {error}",
                &[("layer", &layer.props.name), ("error", &e)],
            )),
        })?;
    }
    Ok(rect)
}

enum Body<'a> {
    Thumbnail,
    Integrated,
    LayerRecord(Vec<u8>, &'a [RawBlock]),
    Record(Box<dyn FnOnce() -> Vec<u8> + 'a>),
    Bytes(&'a [u8]),
    Raster(&'a Layer),
    Mask(&'a Mask, &'a str),
}

/// A layer's pixels (or, `mask`, its mask) too large to reopen.
fn plane_too_large(name: &str, mask: bool) -> Error {
    Error::from(if mask {
        sumi_core::Notice::keyed(
            "图层“{layer}”的蒙版过大，超出 sumi 可重新打开的上限，未保存",
            "Layer “{layer}”: the mask is too large for sumi to reopen; not saved",
            &[("layer", &name)],
        )
    } else {
        sumi_core::Notice::keyed(
            "图层“{layer}”的像素数据过大，超出 sumi 可重新打开的上限，未保存",
            "Layer “{layer}”: the pixels are too large for sumi to reopen; not saved",
            &[("layer", &name)],
        )
    })
}

fn plane_fits<'a, T: 'a>(
    canvas: [u32; 2],
    tiles: impl ExactSizeIterator<Item = (sumi_core::tile::TileKey, &'a [T])>,
    nonzero: impl Fn(&T) -> bool,
    mut remaining: usize,
) -> bool {
    if u64::from(canvas[0]) * u64::from(canvas[1]) <= remaining as u64
        || tiles.len() <= remaining / (TILE * TILE)
    {
        return true;
    }
    for (key, samples) in tiles {
        let (w, h) = container::tile_extent(canvas, key);
        // The writer includes complete 32px blocks on a partial edge.
        if w != 0
            && h != 0
            && samples
                .as_chunks::<TILE>()
                .0
                .iter()
                .take(h.next_multiple_of(B))
                .any(|row| row[..w.next_multiple_of(B)].iter().any(&nonzero))
            && container::charge_tile(&mut remaining, (w, h)).is_err()
        {
            return false;
        }
    }
    true
}

fn validate_save(blocks: &[([u8; 4], u32, Body<'_>)], canvas: [u32; 2]) -> Result<()> {
    if blocks.len() > container::MAX_TOC_ENTRIES {
        return Err(sumi_core::Notice::keyed(
            "文件目录项超出 sumi 可重新打开的上限，未保存",
            "The file has more directory entries than sumi can reopen; not saved",
            &[],
        )
        .into());
    }
    let mut total = 0u64;
    for (_, id, body) in blocks {
        match body {
            Body::Raster(l)
                if !plane_fits(
                    canvas,
                    l.tiles.iter().map(|(&k, t)| (k, t.raw())),
                    |p| p[3] != 0,
                    sumi_core::io::MAX_IMAGE_PIXELS,
                ) =>
            {
                return Err(plane_too_large(&l.props.name, false));
            }
            Body::Mask(mask, name)
                if !plane_fits(
                    canvas,
                    mask.tiles.iter().map(|(&k, t)| (k, t.as_ref())),
                    |v| to_sai_mask(*v) != 0,
                    sumi_core::io::MAX_IMAGE_PIXELS,
                ) =>
            {
                return Err(plane_too_large(name, true));
            }
            Body::LayerRecord(prefix, nested) => {
                // Include the terminator and the alignment up to the next TOC entry.
                let nested_bytes: u64 = nested.iter().map(|b| 8 + b.data.len() as u64).sum();
                let size = (prefix.len() as u64 + nested_bytes + 4).next_multiple_of(4);
                if size > container::MAX_LAYER_RECORD_BYTES {
                    return Err(sumi_core::Notice::keyed(
                        "图层 {id} 的记录超过 1 MiB，未保存",
                        "Layer {id}'s record exceeds 1 MiB; not saved",
                        &[("id", id)],
                    )
                    .into());
                }
                total += size;
                if total > container::MAX_TOTAL_LAYER_RECORD_BYTES {
                    return Err(sumi_core::Notice::keyed(
                        "图层记录总量超过 256 MiB，未保存",
                        "The layer records exceed 256 MiB in total; not saved",
                        &[],
                    )
                    .into());
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Encode a document directly to a seekable destination.
pub(crate) fn save(doc: &Document, out: &mut (impl Write + Seek)) -> Result<()> {
    save_with_cache(doc, out, INTG_CACHE_BYTES)
}

fn save_with_cache(doc: &Document, out: &mut (impl Write + Seek), limit: usize) -> Result<()> {
    let (w, h) = (doc.width, doc.height);
    check_canvas_size(w, h).map_err(|e| match e {
        sumi_core::Error::Notice(n) => Error::Notice(n),
        e => Error::Unsupported(e.to_string()),
    })?;
    let mut flat = Vec::new();
    flatten_tree(&doc.layers, 0, &mut flat);
    if flat.len() > MAX_LAYERS {
        return Err(sumi_core::Notice::keyed(
            "图层数量超过 {max} 层，未保存",
            "There are more than {max} layers; not saved",
            &[("max", &MAX_LAYERS)],
        )
        .into());
    }
    if flat.iter().any(|(_, d)| *d > MAX_DEPTH) {
        return Err(Error::Unsupported(format!(
            "folders are nested deeper than {MAX_DEPTH} levels, which SAI cannot read"
        )));
    }
    let (wu, hu) = (w as usize, h as usize);
    let (bw, bh) = (wu.div_ceil(B), hu.div_ceil(B));
    let rect = [0, 0, bw as i32, bh as i32];
    let background = doc.canvas_background();
    let (bg_code, bg_color) = (background.mode, background.color.0);
    // `intg` channels as SAI derives them from the header's background byte
    // (low 4 bits 0 = transparent: 4 channels with alpha; otherwise 3). SAI's
    // file viewer reads `intg` exactly so and calls the file broken on a
    // mismatch. sumi renders over the paper only when the canvas is opaque,
    // which is the same condition.
    let opaque = bg_code & 0x0F != 0;
    let planes = if opaque { 3 } else { 4 };
    let mut blocks = Vec::new();
    let level = jssf::thumb_level(w, h);
    if level > 0 {
        blocks.push((*b"thum", 0, Body::Thumbnail));
    }
    blocks.push((*b"intg", 0, Body::Integrated));
    // SAI 2 writes object IDs verbatim. Only the order field counts bottom-up.
    // Reserve opaque document blocks during allocation.
    let count = flat.len() as u32;
    let raw: Vec<_> = flat.iter().map(|(l, _)| l.id).collect();
    let extras = doc.file_extra.blocks.iter().map(|(_, id)| *id);
    let reserved = extras
        .clone()
        .chain(doc.file_extra.mask_ids.iter().copied());
    let ids = crate::ids::layer_ids(&raw, reserved);
    let mut occupied = ids.iter().copied().chain(extras).collect();
    let mut mask_ids = vec![None; flat.len()];
    let mut next_id = ids.iter().max().copied().unwrap_or(1) + 1;
    for (i, (l, _)) in flat.iter().enumerate() {
        if l.mask.is_some() {
            mask_ids[i] = Some(crate::ids::free_id(&mut occupied, &mut next_id));
        }
    }
    for (i, (l, depth)) in flat.iter().enumerate() {
        let mask_id = mask_ids[i];
        let layer_id = ids[i];
        let pixel_rect = pixel_rect(l, rect, [w, h])?;
        blocks.push((
            *b"layr",
            layer_id,
            Body::LayerRecord(
                layer_record(
                    l,
                    *depth,
                    layer_id,
                    count - i as u32,
                    mask_id,
                    rect,
                    pixel_rect,
                ),
                &l.file_extra.nested,
            ),
        ));
    }
    // kept table blocks: a vector layer's content, unknown blocks
    for (i, (l, _)) in flat.iter().enumerate() {
        if let Some(r) = &l.pers {
            blocks.push((*b"pers", ids[i], Body::Record(Box::new(|| r.to_bytes()))));
        }
        if let Some(r) = &l.symm {
            blocks.push((*b"symm", ids[i], Body::Record(Box::new(|| r.to_bytes()))));
        }
        if let Some(g) = &l.grid {
            blocks.push((*b"grid", ids[i], Body::Record(Box::new(|| g.to_bytes()))));
        }
        if let Some(t) = &l.text {
            blocks.push((
                *b"text",
                ids[i],
                Body::Record(Box::new(|| sumi_core::text::to_bytes(t))),
            ));
        }
        if let Some(w) = &l.linework {
            let tag = match w.kind {
                sumi_core::linework::LineworkKind::Ink => *b"liwk",
                sumi_core::linework::LineworkKind::Shape => *b"shap",
            };
            blocks.push((tag, ids[i], Body::Record(Box::new(|| w.to_file()))));
        }
        let kept = l.foreign.as_ref().map_or(&[][..], |f| &f.blocks[..]);
        for b in kept.iter().chain(
            l.file_extra
                .blocks
                .iter()
                .filter(|b| b.tag != LPIX_RECT_TAG),
        ) {
            blocks.push((b.tag, ids[i], Body::Bytes(&b.data)));
        }
    }
    for (i, (l, _)) in flat.iter().enumerate() {
        if l.is_raster() {
            blocks.push((*b"lpix", ids[i], Body::Raster(l)));
        }
    }
    for (i, (l, _)) in flat.iter().enumerate() {
        if let (Some(m), Some(mid)) = (&l.mask, mask_ids[i]) {
            blocks.push((*b"mpix", mid, Body::Mask(&m.hide, &l.props.name)));
            for b in &m.blocks {
                blocks.push((b.tag, mid, Body::Bytes(&b.data)));
            }
        }
    }
    for (b, id) in &doc.file_extra.blocks {
        blocks.push((b.tag, *id, Body::Bytes(&b.data)));
    }
    validate_save(&blocks, [w, h])?;
    let header = Header {
        width: w,
        height: h,
        bg_code,
        bg_color,
        top_id: flat
            .iter()
            .position(|(l, _)| l.id != 0 && l.id == doc.file_extra.current_layer)
            .and_then(|i| ids.get(i))
            .or(ids.first())
            .copied()
            .unwrap_or(0),
        active_symmetry: flat
            .iter()
            .position(|(l, _)| l.props.visible && l.is_symmetry_ruler())
            .map_or(0, |i| ids[i]),
        active_pers: flat
            .iter()
            .position(|(l, _)| l.props.visible && l.is_perspective_ruler())
            .map_or(0, |i| ids[i]),
        active_grid: flat
            .iter()
            .position(|(l, _)| l.grid.is_some() && l.props.visible)
            .map_or(0, |i| ids[i]),
        flags: doc.file_extra.flags,
        resolution: doc.resolution,
        effect_tag: *doc.effect_color.tag(),
    };
    out.write_all(&header_bytes(&header, blocks.len()))?;
    out.seek(SeekFrom::Current((16 * blocks.len()) as i64))?;
    let mut table = Vec::with_capacity(16 * blocks.len());
    let mut cache = IntegratedCache {
        remaining: limit,
        ..Default::default()
    };
    for (tag, id, body) in blocks {
        table.extend(tag);
        table.extend(id.to_le_bytes());
        table.extend(out.stream_position()?.to_le_bytes());
        match body {
            Body::Thumbnail => {
                let (tw, th, rgb) =
                    sumi_core::io::thumbnail_rgb_with_tiles(doc, level, |keys, tiles| {
                        cache.capture(doc, planes, keys, tiles);
                    })
                    .map_err(|e| Error::Unsupported(e.to_string()))?;
                out.write_all(&jssf::thum_block(tw, th, &rgb))?;
            }
            Body::Integrated => write_intg(doc, planes, std::mem::take(&mut cache), out)?,
            Body::LayerRecord(prefix, nested) => {
                out.write_all(&prefix)?;
                for b in nested {
                    out.write_all(&b.tag)?;
                    out.write_all(&(b.data.len() as u32).to_le_bytes())?;
                    out.write_all(&b.data)?;
                }
                out.write_all(&0u32.to_le_bytes())?;
            }
            Body::Record(bytes) => out.write_all(&bytes())?,
            Body::Bytes(bytes) => out.write_all(bytes)?,
            Body::Raster(layer) => write_rows(out, bw, bh, layer.tiles.keys(), |by| {
                lpix_row(layer, bw, by)
            })?,
            Body::Mask(mask, _) => {
                write_rows(out, bw, bh, mask.tiles.keys(), |by| mpix_row(mask, bw, by))?
            }
        }
        let padding = (4 - out.stream_position()? % 4) % 4;
        out.write_all(&[0; 3][..padding as usize])?;
    }
    let end = out.stream_position()?;
    out.seek(SeekFrom::Start(64))?;
    out.write_all(&table)?;
    out.seek(SeekFrom::Start(end))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_budget_counts_only_materialized_edge_tiles() {
        // Four in-canvas pixels in the last tile. Samples in the encoded
        // edge block count even when they fall outside those four pixels.
        let mut mask = Mask::new();
        let canvas = [TILE as u32 + 1, 4];
        let fits = |mask: &Mask, limit| {
            plane_fits(
                canvas,
                mask.tiles.iter().map(|(&k, t)| (k, t.as_ref())),
                |v| to_sai_mask(*v) != 0,
                limit,
            )
        };
        mask.tile_mut((0, 0))[0] = 0.25 / f32::from(SAI_ONE);
        mask.set(-1, 0, 1.0);
        mask.set(TILE as i32 + BLOCK, 0, 1.0);
        assert!(fits(&mask, 0));
        mask.set(TILE as i32 + 1, 0, 1.0);
        assert!(fits(&mask, 4));
        assert!(!fits(&mask, 3));
    }

    /// GrazySAI's earlier per-pixel, whole-picture `intg` encoder (the
    /// reference the banded encoder must match byte for byte).
    pub(super) fn encode_intg_reference(rgba: &[u8], w: usize, h: usize, planes: usize) -> Vec<u8> {
        let (bw, bh) = (w.div_ceil(256), h.div_ceil(256));
        let mut table = vec![0u32; bw * bh];
        let mut body = Vec::new();
        for by in 0..bh {
            let rows = (h - by * 256).min(256);
            for bx in 0..bw {
                let start = body.len();
                body.extend([0xFF, (bx & 0xFF) as u8]);
                let cols = (w - bx * 256).min(256);
                let mut above = vec![[0i32; 4]; cols];
                for y in 0..rows {
                    let mut res = vec![[0i32; 4]; cols];
                    let mut left = [0i32; 4];
                    let mut up_left = [0i32; 4];
                    for x in 0..cols {
                        let i = ((by * 256 + y) * w + bx * 256 + x) * 4;
                        let v = [rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]].map(i32::from);
                        let up = above[x];
                        for c in 0..4 {
                            let predicted = ((left[c] as u16)
                                .wrapping_add(up[c] as u16)
                                .saturating_sub(up_left[c] as u16))
                            .min(255) as i32;
                            res[x][c] = v[c] - predicted;
                            left[c] = v[c];
                        }
                        up_left = up;
                        above[x] = v;
                    }
                    let mut wr = BitWriter::new(&mut body);
                    for c in 0..planes {
                        encode_plane(&mut wr, res.iter().map(|r| r[c]));
                    }
                    wr.finish();
                }
                table[by * bw + bx] = (body.len() - start) as u32;
            }
            body.extend([0xFF, (bw & 0xFF) as u8]);
        }
        let mut out = b"dpcm".to_vec();
        for t in table {
            out.extend(t.to_le_bytes());
        }
        out.extend(body);
        out
    }

    #[test]
    fn sparse_rows_match_encoding_every_block_row() {
        let mut layer = Layer::new(1, "sparse");
        let (cols, rows) = (11, 256);
        for y in [None, Some(512), Some(8133)] {
            if let Some(y) = y {
                layer.set_pixel(318, y, [0.3, 0.5, 0., 1.]);
            }
            let mut reference = Cursor::new(Vec::new());
            write_dpcm(&mut reference, rows, |out, sizes| {
                for y in 0..rows {
                    let data = lpix_row(&layer, cols, y);
                    sizes.push(data.len() as u32);
                    out.write_all(&data)?;
                }
                Ok(())
            })
            .unwrap();
            let actual = encode_lpix(&layer, cols, rows);
            assert_eq!(actual, reference.into_inner());
        }
    }

    #[test]
    fn integrated_cache_keeps_noisy_tiles_within_limit() {
        let mut seed = 23u32;
        let noise: Vec<_> = (0..TILE * TILE * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect();
        let payload = intg_payload(&noise, TILE, TILE, 4);
        let old = 8 * 1024 * 1024 / payload.capacity();
        let doc = Document::new(2048, 2048, None).unwrap();
        let keys: Vec<_> = (0..8).flat_map(|y| (0..8).map(move |x| (x, y))).collect();
        let mut cache = IntegratedCache {
            remaining: INTG_CACHE_BYTES,
            ..Default::default()
        };
        cache.capture(&doc, 4, &keys, &vec![noise; 64]);
        assert_eq!(cache.blocks.len(), 64);
        assert_eq!(INTG_CACHE_BYTES - cache.remaining, 64 * payload.len());
        assert!(old < 64);
        eprintln!("64 noisy tiles: {} vs {} composites", 128 - old, 64);
    }

    #[test]
    fn whole_save_is_independent_of_cache_boundaries() {
        let mut doc = Document::new(517, 525, None).unwrap();
        for y in (0..525).step_by(73) {
            for x in 0..517 {
                doc.layers[0].set_pixel(x, y, [(x % 241) as f32 / 512., 0., 0.5, 0.5]);
            }
        }
        let first = intg_payload(&doc.render_tile_rgba8((0, 0), None), TILE, TILE, 4).len();
        let bytes = |limit| {
            let mut out = Cursor::new(Vec::new());
            save_with_cache(&doc, &mut out, limit).unwrap();
            out.into_inner()
        };
        let reference = bytes(0);
        for limit in [
            1,
            first - 1,
            first,
            first + 1,
            8192,
            8 << 20,
            INTG_CACHE_BYTES,
            usize::MAX,
        ] {
            assert_eq!(reference, bytes(limit));
        }
    }

    #[test]
    fn tiled_intg_matches_the_whole_picture_byte_for_byte() {
        for background in [None, Some(sumi_core::Color([29, 67, 103]))] {
            let mut doc = Document::new(700, 531, background).unwrap();
            for y in 240..280 {
                for x in 240..280 {
                    doc.layers[0].set_pixel(x, y, [0.25, 0.0, 0.5, 0.5]);
                }
            }
            doc.layers[0].set_pixel(699, 530, [0.0, 1.0, 0.0, 1.0]);
            let planes = if background.is_some() { 3 } else { 4 };
            let dense = doc.render_rgba8();
            let expected = encode_intg_reference(&dense, 700, 531, planes);
            for limit in [0, 8192, INTG_CACHE_BYTES] {
                let mut cache = IntegratedCache {
                    remaining: limit,
                    ..Default::default()
                };
                let thumb = sumi_core::io::thumbnail_rgb_with_tiles(&doc, 2, |keys, tiles| {
                    cache.capture(&doc, planes, keys, tiles);
                })
                .unwrap();
                assert_eq!(thumb, jssf::thumbnail(&dense, 700, 531, 2));
                let count = cache.blocks.len();
                match limit {
                    0 => assert_eq!(count, 0),
                    INTG_CACHE_BYTES => assert_eq!(count, 5),
                    _ => assert!((1..5).contains(&count)),
                }
                let mut out = Cursor::new(Vec::new());
                write_intg(&doc, planes, cache, &mut out).unwrap();
                assert_eq!(out.into_inner(), expected);
            }
        }
    }

    #[test]
    fn long_names_are_cut_without_splitting_a_character() {
        let name = format!("{}\u{1F58C}", "a".repeat(254));
        let units = name_units(&name);
        assert_eq!(units.len(), 254);
        assert!(String::from_utf16(&units).is_ok());
    }

    #[test]
    fn odd_sized_thumbnail_matches_dense_boxes() {
        for background in [None, Some(sumi_core::Color([31, 67, 103]))] {
            let mut doc = Document::new(513, 21, background).unwrap();
            for y in 0..21 {
                for x in [0, 1, 255, 256, 511, 512] {
                    doc.layers[0].set_pixel(x, y, [0.25, 0.125, 0.0, 0.5]);
                }
            }
            let (w, h, actual) = sumi_core::io::thumbnail_rgb(&doc, 1).unwrap();
            let (rw, rh, reference) = jssf::thumbnail(&doc.render_rgba8(), 513, 21, 1);
            assert_eq!((w, h), (rw, rh));
            // The old f64 matte can round a mathematically exact half down.
            assert!(
                actual
                    .iter()
                    .zip(reference)
                    .all(|(&a, b)| a.abs_diff(b) <= 1)
            );
        }
    }
}
