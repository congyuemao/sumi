//! Turning a `.sai2` file into a sumi document.
//!
//! Ported from GrazySAI (`crates/paint-formats/src/sai2_doc.rs`, commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9), MIT License, Copyright (c) 2026
//! grazyping; see THIRD-PARTY-NOTICES.md. Like GrazySAI, the layer tree is
//! rebuilt from the depths in the layer records, with folders (pass-through
//! from the `pass` blend tag), their opacity, visibility and clipping, and
//! layer masks (`mpix`, flags kept as read).
//!
//! Beyond GrazySAI's reader, nothing in the file is dropped silently:
//! locks, flags, paper textures and layer effects become layer properties;
//! readable linework, shape and text blocks become editable rendered layers.
//! Unsupported or unreadable vector blocks remain [`sumi_core::Foreign`]
//! and are written back unchanged with a warning; unknown nested blocks,
//! unknown table blocks and unknown header fields are kept too. Only SAI's
//! cached data (`lflo`, `mflo`, `fpix`) is dropped.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use sumi_core::document::{MAX_DEPTH, MAX_LAYERS, check_canvas_size};
use sumi_core::linework::{Linework, LineworkKind};
use sumi_core::selection::Mask;
use sumi_core::tile::{TILE, Tile, TileKey, tile_key};
use sumi_core::{
    BlendMode, CanvasBackground, Color, Document, EffectColor, FileExtra, Foreign, Layer,
    LayerMask, Locks, RawBlock, VectorKind,
};

use crate::container::{self, Entry, LayerInfo, Sai2Info, u32_at};
use crate::pixels::{self, BLOCK, MaskBlock, SAI_ONE, SaiPx};
use crate::{Error, Loaded, Result};

/// The blend mode for a tag from the file (trailing spaces trimmed). `None`:
/// a tag sumi does not know.
pub(crate) fn blend_from_tag(tag: &str) -> Option<BlendMode> {
    BlendMode::from_sai_tag(tag)
}

/// A layer's pixels and mask, decoded (possibly on another thread).
#[derive(Default)]
struct Decoded {
    tiles: HashMap<TileKey, Tile>,
    /// Some non-empty blocks lay outside the canvas and were dropped.
    dropped_outside: bool,
    /// The layer's mask values (`None`: the layer has no mask).
    mask: Option<Mask>,
    mask_error: Option<String>,
}

/// A file pixel (BGRA, 0x4000 = 1.0) as a stored sumi pixel (RGBA,
/// 0x8000 = 1.0). Exact.
fn to_stored(p: SaiPx) -> [u16; 4] {
    let f = |v: u16| v.min(SAI_ONE) * 2;
    let a = f(p[3]);
    [f(p[2]).min(a), f(p[1]).min(a), f(p[0]).min(a), a]
}

const PER_SIDE: usize = TILE / BLOCK as usize;
const _: () = assert!(PER_SIDE * PER_SIDE == 64 && TILE.is_multiple_of(BLOCK as usize));

/// A tile made solely of one-color records and skips. An exact occupancy
/// mask distinguishes edges and holes even when the color is the same.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct FlatTile {
    color: SaiPx,
    blocks: u64,
}

impl FlatTile {
    fn expand(self) -> Tile {
        let mut tile = Tile::transparent();
        let mut remaining = self.blocks;
        while remaining != 0 {
            let index = remaining.trailing_zeros() as usize;
            put_block(&mut tile, index, pixels::PixelBlock::Solid(self.color));
            remaining &= remaining - 1;
        }
        tile
    }
}

enum PendingTile {
    Flat(FlatTile),
    Detailed(Tile),
}

impl PendingTile {
    fn put(&mut self, index: usize, px: pixels::PixelBlock<'_>) {
        match self {
            Self::Flat(flat) => {
                if let pixels::PixelBlock::Solid(color) = px
                    && (flat.blocks == 0 || flat.color == color)
                {
                    flat.color = color;
                    flat.blocks |= 1 << index;
                    return;
                }
                let mut tile = flat.expand();
                put_block(&mut tile, index, px);
                *self = Self::Detailed(tile);
            }
            Self::Detailed(tile) => put_block(tile, index, px),
        }
    }
}

fn put_block(tile: &mut Tile, index: usize, px: pixels::PixelBlock<'_>) {
    let b = BLOCK as usize;
    let (ox, oy) = (index % PER_SIDE * b, index / PER_SIDE * b);
    let raw = tile.raw_mut();
    let rows = raw.as_chunks_mut::<TILE>().0[oy..oy + b]
        .iter_mut()
        .map(|row| &mut row[ox..ox + b]);
    match px {
        pixels::PixelBlock::Solid(p) => {
            let value = to_stored(p);
            for row in rows {
                row.fill(value);
            }
        }
        pixels::PixelBlock::Pixels(px) => {
            for (dst, src) in rows.zip(px.chunks_exact(b)) {
                for (out, &p) in dst.iter_mut().zip(src) {
                    *out = to_stored(p);
                }
            }
        }
    }
}

/// A decoded mask block into a sumi mask: a file value `v` (how much is
/// hidden, 0..=0x4000) becomes `v / 16384` (exact).
fn put_mask_block(mask: &mut Mask, bx: i32, by: i32, block: &MaskBlock) {
    let (x0, y0) = (bx * BLOCK, by * BLOCK);
    let tile = mask.tile_mut(tile_key(x0, y0));
    let (ox, oy) = (
        x0.rem_euclid(TILE as i32) as usize,
        y0.rem_euclid(TILE as i32) as usize,
    );
    let b = BLOCK as usize;
    for y in 0..b {
        for x in 0..b {
            tile[(oy + y) * TILE + ox + x] = f32::from(block.get(y * b + x)) / f32::from(SAI_ONE);
        }
    }
}

/// Read the TOC and layer records. The existing container parser accepts a
/// slice, so give it a metadata-only view: all skipped payloads share a
/// one-byte placeholder. Restore the original validated ranges afterwards.
fn read_directory(file: &mut (impl Read + Seek)) -> Result<Sai2Info> {
    let length = file.seek(SeekFrom::End(0))?;
    file.rewind()?;
    let mut header = [0; 64];
    file.read_exact(&mut header).map_err(|e| {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            crate::bad("the file is shorter than a .sai2 header")
        } else {
            e.into()
        }
    })?;
    if &header[..16] != container::MAGIC {
        return Err(crate::bad("this is not a PaintTool SAI 2 file"));
    }
    let count = u32_at(&header, 0x20)? as usize;
    let toc_end = 64 + count as u64 * 16;
    if count > container::MAX_TOC_ENTRIES || toc_end > length {
        return Err(crate::bad("the table of contents is damaged"));
    }
    let mut metadata = header.to_vec();
    metadata.resize(toc_end as usize + 1, 0);
    file.read_exact(&mut metadata[64..toc_end as usize])?;
    let offsets: Vec<_> = metadata[64..toc_end as usize]
        .as_chunks::<16>()
        .0
        .iter()
        .map(|entry| u64::from_le_bytes(entry[8..].try_into().unwrap()))
        .collect();
    let mut ends = offsets.clone();
    ends.push(length);
    ends.sort_unstable();
    let mut ranges = Vec::with_capacity(count);
    let mut layer_offsets = HashMap::new();
    let mut layer_count = 0;
    let mut record_bytes = 0u64;
    for (i, start) in offsets.into_iter().enumerate() {
        if !(toc_end..length).contains(&start) {
            return Err(crate::bad("a block lies outside the file data"));
        }
        let size = ends[ends.partition_point(|&offset| offset <= start)] - start;
        let entry = 64 + i * 16;
        let offset = if &metadata[entry..entry + 4] == b"layr" {
            if size > container::MAX_LAYER_RECORD_BYTES {
                return Err(crate::bad("a layer record is too large"));
            }
            layer_count += 1;
            if layer_count > MAX_LAYERS {
                return Err(Error::Unsupported(format!(
                    "the file exceeds the {MAX_LAYERS} layer limit"
                )));
            }
            // The parser preserves unknown nested blocks for each layer.
            // Charge the actual decoded record sizes, including repeated TOC
            // references, so aliases cannot expand a tiny file without bound.
            record_bytes += size;
            if record_bytes > container::MAX_TOTAL_LAYER_RECORD_BYTES {
                return Err(sumi_core::Notice::LayerRecordsTooLarge.into());
            }
            if let Some(&at) = layer_offsets.get(&start) {
                at
            } else {
                let at = metadata.len();
                metadata.resize(at + size as usize, 0);
                file.seek(SeekFrom::Start(start))?;
                file.read_exact(&mut metadata[at..])?;
                layer_offsets.insert(start, at as u64);
                at as u64
            }
        } else {
            toc_end
        };
        metadata[entry + 8..entry + 16].copy_from_slice(&offset.to_le_bytes());
        ranges.push((
            usize::try_from(start).map_err(|_| crate::bad("block offset exceeds address space"))?,
            usize::try_from(size).map_err(|_| crate::bad("block length exceeds address space"))?,
        ));
    }
    let mut info = container::parse(&metadata)?;
    for (entry, (start, size)) in info.entries.iter_mut().zip(ranges) {
        entry.offset = start;
        entry.len = size;
    }
    Ok(info)
}

/// Bytes that may be kept as raw blocks. Table entries may share an offset,
/// and layers with a repeated id each keep that id's blocks, so without a
/// limit a small file could ask for the same bytes 100000 times over.
/// Blocks that do not overlap add up to at most the file itself; the spare
/// amount pays for the bookkeeping of every entry a table can have and for
/// the few copies a repaired id needs. Only forged files run out.
struct KeptBudget(u64);

impl KeptBudget {
    const SPARE: u64 = 64 << 20;
    /// Roughly what one [`RawBlock`] costs besides its data.
    const PER_BLOCK: u64 = 64;

    fn for_file(length: u64) -> Self {
        Self(length.saturating_add(Self::SPARE))
    }

    fn charge(&mut self, len: usize) -> Result<()> {
        self.0 = self
            .0
            .checked_sub(len as u64 + Self::PER_BLOCK)
            .ok_or_else(|| crate::bad("its table refers to the same data too many times"))?;
        Ok(())
    }
}

fn read_raw(file: &mut (impl Read + Seek), e: &Entry, budget: &mut KeptBudget) -> Result<RawBlock> {
    budget.charge(e.len)?;
    file.seek(SeekFrom::Start(e.offset as u64))?;
    let mut data = Vec::new();
    file.take(e.len as u64).read_to_end(&mut data)?;
    if data.len() != e.len {
        return Err(crate::bad("a kept block is cut short"));
    }
    Ok(RawBlock {
        tag: e.tag,
        data: Arc::from(data),
    })
}

/// Decode one native DPCM block-row at a time through the existing pixel
/// codecs. Each row is an independent stream, including its column markers.
fn read_rows(
    file: &mut (impl Read + Seek),
    e: &Entry,
    rect: [i32; 4],
    mut decode: impl FnMut(&[u8], [i32; 4], i32) -> Result<()>,
) -> Result<()> {
    let [left, top, width, height] = rect;
    if width <= 0 || height <= 0 {
        return Ok(());
    }
    if !(-8192..=8192).contains(&left)
        || !(-8192..=8192).contains(&top)
        || width > 8192
        || height > 8192
    {
        return Err(crate::bad("implausible DPCM layer bounds"));
    }
    file.seek(SeekFrom::Start(e.offset as u64))?;
    let mut input = file.take(e.len as u64);
    let mut tag = [0; 4];
    input.read_exact(&mut tag)?;
    if &tag != b"dpcm" {
        return Err(crate::bad("unknown layer compression"));
    }
    let mut lengths = vec![0; height as usize * 4];
    input.read_exact(&mut lengths)?;
    let mut row = b"dpcm\0\0\0\0".to_vec();
    for (index, encoded_len) in lengths.as_chunks::<4>().0.iter().enumerate() {
        let len = u32::from_le_bytes(*encoded_len) as usize;
        let max_block = if &e.tag == b"lpix" {
            0x3000
        } else {
            u16::MAX as usize
        };
        if len as u64 > input.limit() || len > 2 + width as usize * (4 + max_block) {
            return Err(crate::bad("invalid DPCM row length"));
        }
        row[4..8].copy_from_slice(encoded_len);
        row.resize(8 + len, 0);
        input.read_exact(&mut row[8..])?;
        decode(&row, [left, 0, width, 1], top + index as i32)?;
    }
    Ok(())
}

/// The blocks [`decode_layer_from`] reads for `li`: its mask's `mpix` and, for a
/// raster layer, its `lpix`.
fn layer_entries<'a>(info: &'a Sai2Info, li: &LayerInfo) -> (Option<&'a Entry>, Option<&'a Entry>) {
    let mpix = li
        .mask
        .and_then(|(mask_id, _, _)| info.entry(b"mpix", mask_id));
    let lpix = if li.is_folder {
        None
    } else {
        info.entry(b"lpix", li.id)
    };
    (mpix, lpix)
}

/// One layer's blocks read into memory: its index, the bytes and its
/// `mpix` / `lpix` entries with offsets into those bytes.
type Preloaded = (usize, Vec<u8>, Option<Entry>, Option<Entry>);

/// A layer whose blocks are larger than this together is decoded straight
/// from the file instead of being read into memory first (huge canvases).
const PRELOAD_LIMIT: usize = 256 << 20;

/// Turns a panic in a decoder into an error about the layer: a broken file
/// must not take the program down. It has to be caught here, inside the
/// worker: `thread::scope` panics in turn when a worker it joins has panicked,
/// so looking at the results afterwards would be too late.
fn contain_panic<T>(name: &str, decode: impl FnOnce() -> Result<T>) -> Result<T> {
    // Everything a decoder changes is dropped with its result.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode))
        .unwrap_or_else(|_| Err(crate::bad(format!("layer \"{name}\" could not be decoded"))))
}

/// Every layer's [`decode_layer_from`] result, in file order. The blocks of
/// several layers are read into memory (up to [`PRELOAD_LIMIT`] at a time)
/// and decoded on several threads; the result is the same as decoding the
/// layers one after another from the file.
fn decode_layers(info: &Sai2Info, file: &mut (impl Read + Seek)) -> Vec<Result<Decoded>> {
    let mut results: Vec<Option<Result<Decoded>>> = info.layers.iter().map(|_| None).collect();
    let mut batch: Vec<Preloaded> = Vec::new();
    let mut batch_bytes = 0;
    let flush = |batch: &mut Vec<Preloaded>, results: &mut Vec<Option<Result<Decoded>>>| {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<std::sync::Mutex<Option<Result<Decoded>>>> =
            batch.iter().map(|_| std::sync::Mutex::new(None)).collect();
        crate::share_work(crate::threads().min(batch.len()), || {
            loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((index, bytes, mpix, lpix)) = batch.get(k) else {
                    break;
                };
                let mut cursor = std::io::Cursor::new(bytes.as_slice());
                let li = &info.layers[*index];
                let r = contain_panic(&li.name, || {
                    decode_layer_from(info, &mut cursor, li, mpix.as_ref(), lpix.as_ref())
                });
                if let Ok(mut slot) = slots[k].lock() {
                    *slot = Some(r);
                }
            }
        });
        for ((index, ..), slot) in batch.drain(..).zip(slots) {
            results[index] = slot.into_inner().ok().flatten();
        }
    };
    for (index, li) in info.layers.iter().enumerate() {
        let (mpix, lpix) = layer_entries(info, li);
        let size = mpix
            .map_or(0, |e| e.len)
            .saturating_add(lpix.map_or(0, |e| e.len));
        if size > PRELOAD_LIMIT {
            results[index] = Some(contain_panic(&li.name, || {
                decode_layer_from(info, file, li, mpix, lpix)
            }));
            continue;
        }
        // The blocks one after another in memory, with offsets to match.
        // A block cut short by the end of the file stays short and fails
        // the same way when it is decoded.
        let mut bytes = Vec::with_capacity(size);
        let mut rebased = |e: Option<&Entry>, bytes: &mut Vec<u8>| -> Option<Entry> {
            let e = e?;
            let offset = bytes.len();
            let read = file
                .seek(SeekFrom::Start(e.offset as u64))
                .and_then(|_| file.by_ref().take(e.len as u64).read_to_end(bytes));
            if read.is_err() {
                bytes.truncate(offset);
            }
            Some(Entry {
                offset,
                ..e.clone()
            })
        };
        let mpix = rebased(mpix, &mut bytes);
        let lpix = rebased(lpix, &mut bytes);
        batch_bytes += bytes.len();
        batch.push((index, bytes, mpix, lpix));
        if batch_bytes >= PRELOAD_LIMIT {
            flush(&mut batch, &mut results);
            batch_bytes = 0;
        }
    }
    flush(&mut batch, &mut results);
    results
        .into_iter()
        .map(|r| r.unwrap_or_else(|| Err(crate::bad("a layer was not decoded"))))
        .collect()
}

#[cfg(test)]
pub(crate) const PANIC_LAYER: &str = "injected decoder panic";

/// Decode a layer's pixels (raster layers) and mask (any layer) from the
/// file (`mpix` and `lpix` are its blocks there). Blocks are kept when they lie in the canvas's 32 px block grid;
/// that is all a sumi canvas shows and all that is written back.
fn decode_layer_from(
    info: &Sai2Info,
    file: &mut (impl Read + Seek),
    li: &LayerInfo,
    mpix: Option<&Entry>,
    lpix: Option<&Entry>,
) -> Result<Decoded> {
    // No input is known to make a decoder panic; the test needs one that does.
    #[cfg(test)]
    assert!(li.name != PANIC_LAYER, "injected: decoder bug");
    let mut d = Decoded::default();
    let grid = (
        info.width.div_ceil(BLOCK as u32) as i32,
        info.height.div_ceil(BLOCK as u32) as i32,
    );
    let in_grid = |bx: i32, by: i32| (0..grid.0).contains(&bx) && (0..grid.1).contains(&by);
    let canvas = [info.width, info.height];
    if let Some((_, rect, _flags)) = li.mask {
        let mut mask = Mask::new();
        let mut remaining = sumi_core::io::MAX_IMAGE_PIXELS;
        // a missing `mpix` block is an empty mask, as in GrazySAI
        if let Some(e) = mpix {
            let result = read_rows(file, e, rect, |row, bounds, by| {
                for ((bx, _), block) in pixels::decode_mpix(row, bounds, |bx, _| in_grid(bx, by))? {
                    if matches!(&block, MaskBlock::Values(values) if values.iter().all(|&v| v == 0))
                    {
                        continue;
                    }
                    let key = tile_key(bx * BLOCK, by * BLOCK);
                    if !mask.tiles.contains_key(&key) {
                        container::charge_tile(
                            &mut remaining,
                            container::tile_extent(canvas, key),
                        )?;
                    }
                    put_mask_block(&mut mask, bx, by, &block);
                }
                Ok(())
            });
            match result {
                Ok(()) => mask.prune(),
                // limits (as with the layer's pixels) stop the load
                Err(err @ (Error::Unsupported(_) | Error::Notice(_))) => return Err(err),
                Err(err) => d.mask_error = Some(err.to_string()),
            }
        }
        if d.mask_error.is_none() {
            d.mask = Some(mask);
        }
    }
    let Some(e) = lpix else {
        return Ok(d);
    };
    // visit_lpix still charges the full unshared size before any allocation.
    // Share within this layer only, and detach on the next pixel edit.
    let mut pending = HashMap::new();
    d.dropped_outside = visit_lpix(file, e, li.block_rect, canvas, |bx, by, px| {
        let index = by as usize % PER_SIDE * PER_SIDE + bx as usize % PER_SIDE;
        pending
            .entry(tile_key(bx * BLOCK, by * BLOCK))
            .or_insert_with(|| PendingTile::Flat(FlatTile::default()))
            .put(index, px);
    })?;
    let mut shared = HashMap::new();
    for (key, state) in pending {
        let tile = match state {
            PendingTile::Flat(flat) => shared.entry(flat).or_insert_with(|| flat.expand()).clone(),
            PendingTile::Detailed(tile) => tile,
        };
        d.tiles.insert(key, tile);
    }
    Ok(d)
}

/// Decode and budget a retained pixel stream with its own rectangle, even
/// when the caller only needs to verify it and will copy its bytes verbatim.
pub(crate) fn visit_lpix(
    file: &mut (impl Read + Seek),
    e: &Entry,
    rect: [i32; 4],
    canvas: [u32; 2],
    mut put: impl FnMut(i32, i32, pixels::PixelBlock<'_>),
) -> Result<bool> {
    let mut dropped = false;
    let mut charged = HashSet::new();
    let mut remaining = sumi_core::io::MAX_IMAGE_PIXELS;
    let [cols, rows] = canvas.map(|n| n.div_ceil(BLOCK as u32) as i32);
    read_rows(file, e, rect, |row, bounds, by| {
        let mut budget = Ok(());
        pixels::decode_lpix(row, bounds, |bx, _, px| {
            if !(0..cols).contains(&bx) || !(0..rows).contains(&by) {
                dropped |= !px.is_empty();
                return;
            }
            if !px.is_empty() {
                let key = tile_key(bx * BLOCK, by * BLOCK);
                if budget.is_ok() && charged.insert(key) {
                    budget =
                        container::charge_tile(&mut remaining, container::tile_extent(canvas, key));
                }
                if budget.is_ok() {
                    put(bx, by, px);
                }
            }
        })?;
        budget
    })?;
    Ok(dropped)
}

/// SAI's cached data, regenerated from the layers (not kept).
const CACHE_TAGS: [&[u8; 4]; 1] = [b"fpix"];

/// Table blocks sumi reads into its own model (not kept raw).
const KNOWN_TAGS: [&[u8; 4]; 5] = [b"layr", b"lpix", b"mpix", b"thum", b"intg"];

fn raw(tag: [u8; 4], data: &[u8]) -> RawBlock {
    RawBlock {
        tag,
        data: Arc::from(data),
    }
}

#[cfg(test)]
#[path = "persruler_tests.rs"]
mod persruler_tests;

#[cfg(test)]
#[path = "symmruler_tests.rs"]
mod symmruler_tests;

fn vector_kind(tag: &str) -> VectorKind {
    match tag {
        "liwk" => VectorKind::Linework,
        "shap" => VectorKind::Shape,
        "text" => VectorKind::Text,
        "pers" => VectorKind::PerspectiveRuler,
        "symm" => VectorKind::SymmetryRuler,
        "grid" => VectorKind::PerspectiveGrid,
        _ => VectorKind::Other,
    }
}

fn tag4(s: &str) -> [u8; 4] {
    let mut t = [b' '; 4];
    for (d, b) in t.iter_mut().zip(s.bytes()) {
        *d = b;
    }
    t
}

/// Table entries include up to three zero bytes aligning the next block.
/// Keep the text parser strict: only remove valid container padding.
fn text_block(data: &[u8]) -> Option<sumi_core::text::TextLayer> {
    (0..=3).find_map(|padding| {
        let end = data.len().checked_sub(padding)?;
        if data[end..].iter().any(|&b| b != 0) {
            return None;
        }
        sumi_core::text::parse(&data[..end])
    })
}

struct Builder<'a, R> {
    info: &'a Sai2Info,
    file: &'a mut R,
    ids: Vec<u32>,
    mask_blocks: HashMap<u32, Vec<RawBlock>>,
    /// Each layer's decoded pixels and mask, taken as the tree is built.
    decoded: Vec<Option<Result<Decoded>>>,
    kept: KeptBudget,
    warnings: Vec<String>,
}

impl<R: Read + Seek> Builder<'_, R> {
    fn warn(&mut self, msg: String) {
        if !self.warnings.contains(&msg) {
            self.warnings.push(msg);
        }
    }

    /// The layers from `*pos` while their depth is at least `depth`, bottom
    /// to top. The file lists layers top to bottom; a layer belongs to the
    /// nearest folder above it whose depth is one less (GrazySAI's rule).
    fn build(&mut self, pos: &mut usize, depth: u32) -> Result<Vec<Layer>> {
        let info = self.info;
        let infos = &info.layers;
        let mut top_down = Vec::new();
        while *pos < infos.len() && u32::from(infos[*pos].depth) >= depth {
            let idx = *pos;
            *pos += 1;
            let li = &infos[idx];
            if depth as usize > MAX_DEPTH {
                return Err(crate::bad(format!(
                    "layer \"{}\" is nested deeper than {MAX_DEPTH} folder levels",
                    li.name
                )));
            }
            let id = self.ids[idx];
            if id != li.id {
                self.warn(format!(
                    "layer \"{}\": invalid or duplicate id {} reassigned to {id}",
                    li.name, li.id
                ));
            }
            let mut layer = if li.is_folder {
                let children = self.build(pos, depth + 1)?;
                let mut f = Layer::folder(id, li.name.clone(), children);
                f.props.pass_through = li.blend == "pass";
                f
            } else {
                Layer::new(id, li.name.clone())
            };
            layer.props.opacity = li.opacity.min(100) as f32 / 100.0;
            layer.props.visible = li.visible;
            layer.props.clipping = li.clipping;
            let [locks, f54, f55] = li.flags;
            layer.props.locks = Locks::from_bits(locks);
            layer.props.selection_source = f54 & 0x80 != 0;
            // bit 6 is "open" for folders; elsewhere it is kept as read
            let open_bit = if li.is_folder { 0x40 } else { 0 };
            layer.props.open = !li.is_folder || f55 & 0x40 != 0;
            layer.props.paper = li.paper.clone();
            layer.props.fringe = li.fringe.clone();
            layer.props.binary = li.binary.clone();
            layer.file_extra = FileExtra {
                nested: li.unknown.iter().map(|(t, d)| raw(*t, d)).collect(),
                blocks: Vec::new(),
                bits: [locks & 0x78, f54 & 0x7E, f55 & !(0x01 | open_bit)],
            };
            let vector = !matches!(li.kind.as_str(), "norm" | "fold");
            // the layer's own table blocks that sumi does not model
            let mask_id = li.mask.map(|m| m.0);
            let own: Vec<RawBlock> = info
                .entries
                .iter()
                .filter(|e| e.id == li.id && !(e.tag == *b"mpix" && Some(e.id) == mask_id))
                .filter(|e| {
                    !KNOWN_TAGS.contains(&&e.tag) || vector && matches!(&e.tag, b"lpix" | b"mpix")
                })
                .filter(|e| !CACHE_TAGS.contains(&&e.tag))
                .map(|e| read_raw(self.file, e, &mut self.kept))
                .collect::<Result<_>>()?;
            // 钢笔图层 / 形状图层: sumi reads the objects and draws them
            let lw_kind = match li.kind.as_str() {
                "liwk" => Some(LineworkKind::Ink),
                "shap" => Some(LineworkKind::Shape),
                _ => None,
            };
            let mut own = own;
            let keep_lpix = own.iter().any(|b| b.tag == *b"lpix");
            let mut linework = None;
            if let Some(k) = lw_kind
                && let Some(i) = own.iter().position(|b| b.tag == tag4(&li.kind))
            {
                match Linework::from_file(&own[i].data, k) {
                    Ok(w) => {
                        own.remove(i);
                        linework = Some(w);
                    }
                    Err(e) => self.warn(format!(
                        "layer \"{}\": its vector objects could not be read ({e}); kept unchanged",
                        li.name
                    )),
                }
            }
            let text = if li.kind == "text" {
                own.iter().position(|b| b.tag == *b"text").and_then(|i| {
                    text_block(&own[i].data).inspect(|_| {
                        own.remove(i);
                    })
                })
            } else {
                None
            };
            if li.kind == "text" && text.is_none() {
                self.warn(format!(
                    "layer \"{}\": invalid text or text limits exceeded; kept unchanged without rendering",
                    li.name
                ));
            }
            let pers = if li.kind == "pers" {
                own.iter().position(|b| b.tag == *b"pers").and_then(|i| {
                    sumi_core::persruler::PerspectiveRuler::parse(&own[i].data).inspect(|_| {
                        own.remove(i);
                    })
                })
            } else {
                None
            };
            if li.kind == "pers" {
                layer.props.visible = li.id != 0 && li.id == self.info.active_pers;
            }
            let symm = if li.kind == "symm" {
                // The 0x34 header reference selects one row even when duplicate
                // native IDs need repair. A disabled ruler can still be edited.
                layer.props.visible = li.id != 0
                    && li.id == self.info.active_symmetry
                    && infos.iter().position(|l| l.id == li.id && l.kind == "symm") == Some(idx);
                own.iter().position(|b| b.tag == *b"symm").and_then(|i| {
                    sumi_core::symmruler::SymmetryRuler::parse(&own[i].data).inspect(|_| {
                        own.remove(i);
                    })
                })
            } else {
                None
            };
            let grid = if li.kind == "grid" {
                own.iter().position(|b| b.tag == *b"grid").and_then(|i| {
                    sumi_core::persgrid::PerspectiveGrid::parse(&own[i].data).inspect(|_| {
                        own.remove(i);
                    })
                })
            } else {
                None
            };
            if li.kind == "grid" && grid.is_none() {
                self.warn(format!(
                    "layer \"{}\": invalid perspective grid; kept unchanged",
                    li.name
                ));
            }
            let drawn = linework.is_some() || text.is_some();
            if let Some(w) = linework {
                layer.tiles = w.render((info.width, info.height), None, li.paper.as_ref());
                layer.linework = Some(std::sync::Arc::new(w));
                layer.file_extra.blocks = own;
            } else if let Some(t) = text {
                layer.tiles = sumi_core::text::render(&t, (info.width, info.height));
                layer.text = Some(Arc::new(t));
                layer.file_extra.blocks = own;
            } else if let Some(r) = pers {
                layer.attach_perspective_ruler(Arc::new(r));
                layer.file_extra.blocks = own;
            } else if let Some(r) = symm {
                layer.attach_symmetry_ruler(Arc::new(r));
                layer.file_extra.blocks = own;
            } else if let Some(g) = grid {
                layer.grid = Some(Arc::new(g));
                // sumi keeps "active" as the grid layer's visibility.
                layer.props.visible = li.id != 0 && li.id == self.info.active_grid;
                layer.file_extra.blocks = own;
            } else if vector {
                layer.foreign = Some(Foreign {
                    kind: vector_kind(&li.kind),
                    tag: tag4(&li.kind),
                    blocks: own,
                });
            } else {
                layer.file_extra.blocks = own;
            }
            if keep_lpix {
                let bytes = li.block_rect.map(i32::to_le_bytes);
                layer
                    .file_extra
                    .blocks
                    .push(raw(container::LPIX_RECT_TAG, bytes.as_flattened()));
            }
            layer.props.blend = blend_from_tag(&li.blend).unwrap_or_else(|| {
                self.warn(format!(
                    "blend mode \"{}\" is not supported and was replaced by Normal",
                    li.blend
                ));
                BlendMode::Normal
            });
            {
                let d = self.decoded[idx]
                    .take()
                    .unwrap_or_else(|| Err(crate::bad("a layer was decoded twice")))?;
                if d.dropped_outside {
                    self.warn(format!(
                        "layer \"{}\": pixels outside the canvas were dropped",
                        li.name
                    ));
                }
                if let Some(e) = d.mask_error {
                    self.warn(format!(
                        "layer \"{}\": its layer mask could not be read ({e})",
                        li.name
                    ));
                }
                if let (Some(hide), Some((mid, _, flags))) = (d.mask, li.mask) {
                    layer.mask = Some(LayerMask {
                        hide: std::sync::Arc::new(hide),
                        enabled: !li.mask_disabled,
                        blocks: self.mask_blocks.remove(&mid).unwrap_or_default(),
                        flags,
                    });
                }
                // a vector layer's pixels (if the file has any) stay in
                // its kept blocks
                if !vector {
                    layer.tiles = d.tiles;
                    layer.prune();
                }
            }
            let what = match li.kind.as_str() {
                "norm" | "fold" => None,
                "text" if drawn => None,
                "liwk" if drawn => None,
                "shap" if drawn => None,
                "pers" if layer.pers.is_some() => None,
                "symm" if layer.symm.is_some() => None,
                "grid" if layer.grid.is_some() => None,
                "liwk" => Some("linework layer"),
                "shap" => Some("shape layer"),
                "text" => Some("text layer"),
                "pers" | "grid" => Some("perspective ruler layer"),
                "symm" => Some("symmetry ruler layer"),
                _ => Some("layer of an unknown kind"),
            };
            if let Some(what) = what {
                self.warn(format!(
                    "{what} \"{}\" is kept and saved unchanged, but sumi cannot show or edit it yet",
                    li.name
                ));
            }
            if let Some(paper) = &li.paper
                && sumi_core::texture::texture(sumi_core::texture::Kind::Paper, &paper.name)
                    .is_none()
            {
                self.warn(format!(
                    "layer \"{}\": paper texture \"{}\" is not on this computer (sumi reads                      PaintTool SAI 2's papertex folder): kept and saved, but not drawn",
                    li.name, paper.name
                ));
            }
            top_down.push(layer);
        }
        top_down.reverse();
        Ok(top_down)
    }
}

/// SAI allows canvases up to 100000 px per side; sumi refuses what it cannot hold.
pub(crate) fn check_size(info: &Sai2Info) -> Result<()> {
    check_canvas_size(info.width, info.height).map_err(|e| Error::Unsupported(e.to_string()))
}

/// Read a native document from its directory, without reading its flattened preview.
pub(crate) fn load(mut file: impl Read + Seek) -> Result<Loaded> {
    let info = read_directory(&mut file)?;
    check_size(&info)?;
    let background = CanvasBackground {
        mode: info.bg_code,
        color: Color(info.bg_color),
    };
    let mut doc = Document::new(info.width, info.height, background.paper())
        .map_err(|e| Error::Unsupported(e.to_string()))?;
    doc.set_canvas_background(background);
    doc.layers.clear();
    let raw_ids: Vec<_> = info.layers.iter().map(|l| l.id).collect();
    let mut owners: HashSet<_> = raw_ids.iter().copied().collect();
    let mask_ids = info.layers.iter().filter_map(|l| l.mask.map(|m| m.0));
    let independent_ids = info
        .entries
        .iter()
        .map(|e| e.id)
        .chain(mask_ids.clone())
        .filter(|id| !owners.contains(id));
    doc.file_extra.mask_ids = mask_ids.clone().filter(|id| !owners.contains(id)).collect();
    let mask_owners: HashSet<_> = doc.file_extra.mask_ids.iter().copied().collect();
    let mut mask_blocks = HashMap::<u32, Vec<RawBlock>>::new();
    let mut kept = KeptBudget::for_file(file.seek(SeekFrom::End(0))?);
    for e in &info.entries {
        if mask_owners.contains(&e.id)
            && !KNOWN_TAGS.contains(&&e.tag)
            && !CACHE_TAGS.contains(&&e.tag)
        {
            mask_blocks
                .entry(e.id)
                .or_default()
                .push(read_raw(&mut file, e, &mut kept)?);
        }
    }
    let decoded = decode_layers(&info, &mut file)
        .into_iter()
        .map(Some)
        .collect();
    let mut b = Builder {
        decoded,
        mask_blocks,
        kept,
        info: &info,
        file: &mut file,
        ids: crate::ids::layer_ids(&raw_ids, independent_ids),
        warnings: Vec::new(),
    };
    let mut pos = 0;
    let layers = b.build(&mut pos, 0)?;
    doc.file_extra.current_layer = info
        .layers
        .iter()
        .position(|l| l.id != 0 && l.id == info.current_layer)
        .map_or(0, |i| b.ids[i]);
    let mut warnings = b.warnings;
    doc.layers = layers;
    doc.resolution = info.resolution;
    doc.effect_color = EffectColor::from_tag(&info.effect_tag).unwrap_or_else(|| {
        warnings.push(format!(
            "unknown layer effect color \"{}\"; Normal is used",
            String::from_utf8_lossy(&info.effect_tag)
        ));
        EffectColor::Normal
    });
    doc.file_extra.flags = info.flags;
    // table blocks that belong to no layer: kept with their ids
    // If a mask could not be decoded, keep its unknown blocks with their original id.
    owners.extend(
        mask_owners
            .iter()
            .filter(|id| !b.mask_blocks.contains_key(id)),
    );
    for e in &info.entries {
        if !owners.contains(&e.id) && !KNOWN_TAGS.contains(&&e.tag) && !CACHE_TAGS.contains(&&e.tag)
        {
            doc.file_extra
                .blocks
                .push((read_raw(b.file, e, &mut b.kept)?, e.id));
        }
    }
    // A SAI file has no sumi allocation cursor. Start above its layers;
    // snapshots instead restore their exact cursor, including after wrap.
    doc.set_next_id(b.ids.iter().max().copied().unwrap_or(1) + 1);
    if doc.raster_count() == 0 {
        // Without room for it the document could be opened but never saved.
        if info.layers.len() >= MAX_LAYERS {
            return Err(Error::Unsupported(format!(
                "the file has {MAX_LAYERS} layers but no raster layer, and no room to add one"
            )));
        }
        let id = doc.alloc_id();
        doc.layers.push(Layer::new(id, sumi_core::names::layer(1)));
        warnings.push("the file has no raster layers; an empty layer was added".into());
    }
    let warnings = warnings.into_iter().map(sumi_core::Notice::Text).collect();
    Ok(Loaded { doc, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliased_layer_records_still_receive_distinct_document_ids() {
        let mut doc = Document::new(33, 19, None).unwrap();
        let second = doc.alloc_id();
        doc.layers.push(Layer::new(second, "Second"));
        let mut bytes = crate::save_bytes(&doc).unwrap();
        let entries = container::parse(&bytes).unwrap().entries;
        let layers: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| &entry.tag == b"layr")
            .collect();
        // Alias both entries to the last layer body, whose end still comes
        // from the following lpix entry. The earlier preview absorbs the
        // unused first body. The original slice parser accepts this layout.
        let last_offset = layers[1].1.offset as u64;
        let toc_offset = 64 + layers[0].0 * 16 + 8;
        bytes[toc_offset..toc_offset + 8].copy_from_slice(&last_offset.to_le_bytes());
        let reference = container::parse(&bytes).unwrap();
        assert_eq!(reference.layers[0], reference.layers[1]);
        let back = crate::load_bytes(&bytes).unwrap().doc;
        assert_eq!(back.layers.len(), 2);
        assert_ne!(back.layers[0].id, back.layers[1].id);
        assert_eq!(back.layers[0].props.name, back.layers[1].props.name);
    }

    #[test]
    fn document_reader_skips_both_preview_payloads() {
        use std::io::{self, Cursor};

        struct WithoutPreviews<'a> {
            file: Cursor<&'a [u8]>,
            previews: Vec<std::ops::Range<u64>>,
        }

        impl Seek for WithoutPreviews<'_> {
            fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
                self.file.seek(pos)
            }
        }

        impl Read for WithoutPreviews<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let start = self.file.position();
                let end = start + buf.len() as u64;
                assert!(!self.previews.iter().any(|p| start < p.end && p.start < end));
                self.file.read(buf)
            }
        }

        let mut doc = Document::new(513, 35, None).unwrap();
        doc.layers[0].set_pixel(512, 34, [0., 1., 0., 1.]);
        let bytes = crate::save_bytes(&doc).unwrap();
        let previews = container::parse(&bytes)
            .unwrap()
            .entries
            .into_iter()
            .filter(|e| matches!(&e.tag, b"thum" | b"intg"))
            .map(|e| e.offset as u64..(e.offset + e.len) as u64)
            .collect::<Vec<_>>();
        assert_eq!(previews.len(), 2);
        let back = load(WithoutPreviews {
            file: Cursor::new(&bytes),
            previews,
        })
        .unwrap()
        .doc;
        assert_eq!(back.layers[0].pixel(512, 34), [0., 1., 0., 1.]);
    }

    #[test]
    fn malicious_text_keeps_the_rest_of_the_document() {
        use sumi_core::text::{self, TextLayer, TextRun};
        let mut doc = Document::new(32, 32, None).unwrap();
        doc.layers[0].set_pixel(1, 1, [1., 0., 0., 1.]);
        let mut text = TextLayer::new(
            [0.; 2],
            TextRun {
                text: "A".into(),
                font: "Arial".into(),
                size: 1e7,
                color: Color::BLACK,
                bold: false,
                italic: false,
            },
        );
        for invalid in [false, true] {
            text.origin[0] = if invalid { f64::INFINITY } else { 0. };
            let mut layer = Layer::new(doc.alloc_id(), "crafted text");
            layer.foreign = Some(Foreign {
                kind: VectorKind::Text,
                tag: *b"text",
                blocks: vec![RawBlock {
                    tag: *b"text",
                    data: Arc::from(text::to_bytes(&text)),
                }],
            });
            doc.layers.truncate(1);
            doc.layers.push(layer);
            let loaded = crate::load_bytes(&crate::save_bytes(&doc).unwrap()).unwrap();
            assert_eq!(loaded.doc.layers[0].pixel(1, 1), doc.layers[0].pixel(1, 1));
            if invalid {
                assert!(loaded.doc.layers[1].text.is_none());
                assert!(loaded.doc.layers[1].foreign.is_some());
                assert!(
                    loaded
                        .warnings
                        .iter()
                        .any(|w| w.to_string().contains("text limits"))
                );
            } else {
                assert_eq!(
                    loaded.doc.layers[1].text.as_ref().unwrap().runs[0].size,
                    1000.
                );
            }
        }
    }

    #[test]
    fn blend_tags_map_both_ways() {
        for mode in BlendMode::MENU {
            let tag = crate::write::blend_tag(mode);
            let text = String::from_utf8_lossy(tag).trim_end().to_string();
            assert_eq!(blend_from_tag(&text), Some(mode), "{text}");
        }
        assert_eq!(blend_from_tag("pass"), Some(BlendMode::Normal));
        assert_eq!(blend_from_tag("lum"), Some(BlendMode::Luminosity));
        assert_eq!(blend_from_tag("what"), None);
    }

    #[test]
    fn independent_custom_color_survives_native_and_recovery_roundtrips() {
        let mut doc = Document::new(2, 2, None).unwrap();
        for mode in [0x00, 0x10, 0x20, 0x30, 0x40, 0x01, 0x11, 0x21] {
            let background = CanvasBackground {
                mode,
                color: Color([0x19, 0x2a, 0x3b]),
            };
            doc.set_canvas_background(background);
            let saved = crate::load_bytes(&crate::save_bytes(&doc).unwrap()).unwrap();
            let recovered =
                crate::snapshot::decode(&crate::snapshot::encode(&doc).unwrap()).unwrap();
            for loaded in [&saved.doc, &recovered] {
                assert_eq!(loaded.canvas_background(), background);
                assert_eq!(loaded.background, background.paper());
            }
        }
    }

    #[test]
    fn background_codes_follow_grazysai() {
        let background_from_code = |mode, rgb| {
            CanvasBackground {
                mode,
                color: Color(rgb),
            }
            .paper()
        };
        let c = [1, 2, 3];
        assert_eq!(background_from_code(0x01, c), Some(Color::WHITE));
        assert_eq!(background_from_code(0x11, c), Some(Color::BLACK));
        assert_eq!(background_from_code(0x21, c), Some(Color(c)));
        assert_eq!(
            background_from_code(0x31, c),
            Some(Color::WHITE),
            "unknown opaque kind"
        );
        for code in [0x00, 0x10, 0x20, 0x30, 0x40] {
            assert_eq!(background_from_code(code, c), None, "{code:#x}");
        }
        assert_eq!(
            background_from_code(0x50, c),
            Some(Color::WHITE),
            "unknown transparent kind"
        );
        // and what the writer produces reads back as the same paper
        for bg in [
            None,
            Some(Color::WHITE),
            Some(Color::BLACK),
            Some(Color([9, 99, 199])),
        ] {
            assert_eq!(CanvasBackground::from_paper(bg).paper(), bg);
        }
    }
}
