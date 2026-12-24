//! The `.sai2` container: header, table of contents, layer records (`layr`).
//!
//! Ported from GrazySAI (`crates/paint-formats/src/sai2.rs`, commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9), MIT License, Copyright (c) 2026
//! grazyping; see THIRD-PARTY-NOTICES.md. Format notes from GrazySAI's
//! `docs/03-sai2-format.md` and `docs/26-layer-masks.md`.
//!
//! All numbers are little-endian.
//!
//! Header (64 bytes):
//! - 0x00: signature `SAI-CANVAS-TYPE0`;
//! - 0x10: canvas flags, by byte: 0 always 0; 1 the background (low 4 bits
//!   0 = transparent, 1 = opaque; high 4 bits the kind: a transparent canvas
//!   is shown as 0 light checker, 1 dark checker, 2 white, 3 black, 4 the
//!   color at 0x38; an opaque one is 0 white, 1 black, 2 the color at 0x38);
//!   2 at most 3; 3 is 0 or 1;
//! - 0x14 width, 0x18 height in pixels;
//! - 0x1C print resolution, dots per centimetre × 65536;
//! - 0x20 number of table entries;
//! - 0x24 current layer ID, 0x28 active perspective ruler, 0x30 active grid,
//!   0x34 active symmetry ruler (zero denotes no reference);
//! - 0x38 canvas background color R, G, B and `ff`;
//! - 0x3C "Layer Effect Color" tag: `norm`, `vivd`, `deep`, `mult`, `ver1`.
//!
//! Table of contents: right after the header, 16 bytes per entry: tag (4
//! chars), id (u32), offset from the start of the file (u64). A block ends
//! where the next block (by offset) starts.
//!
//! Layer record `layr` (56-byte head, then nested blocks):
//! - 4 id; 8 zero; 12 internal order number (bottom to top from 1);
//! - 16 kind: `norm` raster, `fold` folder, `liwk` linework, `shap` shapes,
//!   `text`, `pers` perspective ruler, `grid` perspective grid;
//! - 28 layer area as four i32 in 32 px blocks: left, top, width, height
//!   (from the canvas origin; may be negative / extend past the canvas);
//! - 44 blend tag; 48 opacity 0..=100;
//! - 52 nesting depth (0 = top level; a layer belongs to the nearest folder
//!   above it in the list whose depth is one less; SAI allows 10 levels);
//! - 53 locks; 54 bit 0 visible, bit 7 "selection source";
//! - 55 bit 0 clipping, bit 6 folder open;
//! - 56.. nested blocks: tag, u32 length, data; a zero tag ends the list.
//!   `name` = u16 character count + UTF-16; `ptex` = paper texture;
//!   `lmsk` = layer mask (u32 id of the `mpix` block, area in 32 px blocks:
//!   left, top, width, height, four flag bytes); `frng` = fringe effect
//!   (kind tag, u16 width, u16 strength); `ceff` = binary color effect
//!   (`cbin`, u32 threshold, u32); `lflo`, `mflo` = SAI's cached areas of
//!   a folder and a mask (dropped: sumi does not keep them up to date);
//!   `smsk` = sumi's own: the mask is switched off. Other nested blocks are
//!   kept as they are and written back.

use std::collections::HashMap;

use sumi_core::{BinaryColor, Fringe, PaperTexture};

use crate::{Result, bad};

pub(crate) const MAGIC: &[u8; 16] = b"SAI-CANVAS-TYPE0";

// In a layer's retained table blocks, this known (never opaque) tag holds
// the 16 rectangle bytes from its layr record alongside a verbatim lpix.
// Snapshots already preserve retained blocks. Native saves fold it back
// into the regenerated record instead of emitting a second layr.
pub(crate) const LPIX_RECT_TAG: [u8; 4] = *b"layr";

/// Largest canvas side SAI 2 itself allows.
pub(crate) const MAX_SAI_SIDE: u32 = 100_000;
pub(crate) const MAX_TOC_ENTRIES: usize = 100_000;
pub(crate) const MAX_LAYER_RECORD_BYTES: u64 = 1 << 20;
pub(crate) const MAX_TOTAL_LAYER_RECORD_BYTES: u64 = 256 << 20;

/// Charge only the part of a materialized tile inside the native canvas.
pub(crate) fn tile_extent(
    [width, height]: [u32; 2],
    (tx, ty): sumi_core::tile::TileKey,
) -> (usize, usize) {
    let side = sumi_core::TILE as i64;
    let extent = |pixels, tile| {
        if tile < 0 {
            0
        } else {
            (i64::from(pixels) - i64::from(tile) * side).clamp(0, side) as usize
        }
    };
    (extent(width, tx), extent(height, ty))
}

pub(crate) fn charge_tile(remaining: &mut usize, (w, h): (usize, usize)) -> Result<()> {
    *remaining = remaining.checked_sub(w * h).ok_or_else(|| {
        crate::Error::from(sumi_core::Notice::OutOfMemory(
            sumi_core::notice::Memory::LayerTiles,
        ))
    })?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub tag: [u8; 4],
    pub id: u32,
    pub offset: usize,
    pub len: usize,
}

impl Entry {
    /// The block's bytes (offset and length were checked against the file).
    pub fn data<'a>(&self, file: &'a [u8]) -> &'a [u8] {
        &file[self.offset..self.offset + self.len]
    }
}

/// sumi's own nested block in a layer record: byte 0 is 0 when the
/// layer's mask is switched off (written only then; SAI skips unknown
/// nested blocks, as GrazySAI's own `gs..` blocks show).
pub(crate) const SUMI_MASK_TAG: &[u8; 4] = b"smsk";

/// A layer mask reference: `mpix` block id, area in 32 px blocks, flags.
pub(crate) type MaskRef = (u32, [i32; 4], [u8; 4]);

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LayerInfo {
    pub id: u32,
    pub is_folder: bool,
    /// Layer area in 32 px blocks as in the file: left, top, width, height.
    pub block_rect: [i32; 4],
    /// Clipping: the layer only shows inside the layer below it.
    pub clipping: bool,
    /// Nesting depth: 0 is the top level, 1 inside a folder and so on.
    pub depth: u8,
    /// Kind as in the file: `norm`, `fold`, `liwk`, `shap`, `text`, `pers`, `grid`.
    pub kind: String,
    pub blend: String,
    pub opacity: u32,
    pub visible: bool,
    /// Record bytes 53 (locks), 54 (bit 0 visible, bit 7 selection source)
    /// and 55 (bit 0 clipping, bit 6 folder open), as read.
    pub flags: [u8; 3],
    pub name: String,
    pub paper: Option<PaperTexture>,
    pub fringe: Option<Fringe>,
    pub binary: Option<BinaryColor>,
    pub mask: Option<MaskRef>,
    /// sumi's private `smsk` block says the mask is switched off.
    pub mask_disabled: bool,
    /// Other nested blocks (tag, data), kept to be written back.
    pub unknown: Vec<([u8; 4], Vec<u8>)>,
}

#[derive(Debug, Clone)]
pub(crate) struct Sai2Info {
    pub width: u32,
    pub height: u32,
    /// Background code (header byte 0x11) and color (0x38).
    pub bg_code: u8,
    pub bg_color: [u8; 3],
    /// Display units for dimensions and print resolution (header bytes 0x12, 0x13).
    pub flags: [u8; 2],
    /// Print resolution (0x1C): dots per centimetre × 65536.
    pub resolution: u32,
    /// "Layer Effect Color" tag (0x3C).
    pub effect_tag: [u8; 4],
    /// Layer id of the document's one active perspective grid (0x30), 0 for
    /// none. SAI draws and snaps to this grid only; grid rows have no eye.
    pub active_grid: u32,
    pub current_layer: u32,
    pub active_symmetry: u32,
    /// Active perspective ruler layer id, or zero.
    pub active_pers: u32,
    pub entries: Vec<Entry>,
    /// In table order (top of the stack first).
    pub layers: Vec<LayerInfo>,
    /// First entry for each (tag, id).
    index: HashMap<([u8; 4], u32), usize>,
}

impl Sai2Info {
    /// The first table entry with this tag and id.
    pub fn entry(&self, tag: &[u8; 4], id: u32) -> Option<&Entry> {
        self.index.get(&(*tag, id)).map(|&i| &self.entries[i])
    }
}

pub(crate) fn u32_at(b: &[u8], o: usize) -> Result<u32> {
    let s = b
        .get(o..o + 4)
        .ok_or_else(|| bad("a block is shorter than expected"))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn tag_text(t: &[u8]) -> String {
    String::from_utf8_lossy(t).trim_end().to_string()
}

fn utf16(body: &[u8], count: usize) -> String {
    let units: Vec<u16> = body
        .as_chunks::<2>()
        .0
        .iter()
        .take(count)
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
}

fn parse_layer(d: &[u8]) -> Result<LayerInfo> {
    if d.len() < 56 || &d[0..4] != b"layr" {
        return Err(bad("a layer record is damaged"));
    }
    let mut block_rect = [0i32; 4];
    for (i, b) in block_rect.iter_mut().enumerate() {
        *b = u32_at(d, 28 + i * 4)? as i32;
    }
    let mut name = String::new();
    let mut paper = None;
    let mut fringe = None;
    let mut binary = None;
    let mut mask = None;
    let mut mask_disabled = false;
    let mut unknown = Vec::new();
    let mut o = 56;
    // The zero tag ends the list. Behind it there may be anything up to the
    // next block: a table entry has no length of its own.
    while o + 8 <= d.len() && d[o..o + 4] != [0; 4] {
        let len = u32_at(d, o + 4)? as usize;
        let body = o
            .checked_add(8 + len)
            .and_then(|end| d.get(o + 8..end))
            .ok_or_else(|| bad("a nested block runs past its layer record"))?;
        let tag: [u8; 4] = [d[o], d[o + 1], d[o + 2], d[o + 3]];
        let u16_at = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
        if &tag == b"name" && body.len() >= 2 {
            let n = u16_at(0) as usize;
            name = utf16(&body[2..], n);
        } else if &tag == b"ptex" && body.len() >= 8 {
            let n = u16_at(6) as usize;
            paper = Some(PaperTexture {
                name: utf16(&body[8..], n).trim_end_matches('\0').to_string(),
                strength: u16_at(0),
                scale: u16_at(2),
                flag: u16_at(4),
            });
        } else if &tag == b"frng" && body.len() >= 8 {
            fringe = Some(Fringe {
                kind: tag_text(&body[0..4]),
                width: u16_at(4),
                strength: u16_at(6),
            });
        } else if &tag == b"ceff" && body.len() >= 12 && &body[0..4] == b"cbin" {
            binary = Some(BinaryColor {
                threshold: u32_at(body, 4)?,
                extra: u32_at(body, 8)?,
            });
        } else if &tag == b"lflo" || &tag == b"mflo" {
            // SAI's cached areas: not kept (see the module notes)
        } else if &tag == b"lmsk" && body.len() >= 24 {
            let v = |i: usize| u32::from_le_bytes([body[i], body[i + 1], body[i + 2], body[i + 3]]);
            let rect = [v(4), v(8), v(12), v(16)].map(|x| (x as i32).clamp(-100_000, 100_000));
            mask = Some((v(0), rect, [body[20], body[21], body[22], body[23]]));
        } else if &tag == SUMI_MASK_TAG && !body.is_empty() {
            mask_disabled = body[0] == 0;
        } else {
            unknown.push((tag, body.to_vec()));
        }
        o += 8 + len;
    }
    Ok(LayerInfo {
        id: u32_at(d, 4)?,
        is_folder: &d[16..20] == b"fold",
        block_rect,
        clipping: d[55] & 0x01 != 0,
        depth: d[52],
        kind: tag_text(&d[16..20]),
        blend: tag_text(&d[44..48]),
        opacity: u32_at(d, 48)?,
        visible: d[54] & 1 != 0,
        flags: [d[53], d[54], d[55]],
        name,
        paper,
        fringe,
        binary,
        mask,
        mask_disabled,
        unknown,
    })
}

/// Parse the header, the table of contents and every layer record.
pub(crate) fn parse(file: &[u8]) -> Result<Sai2Info> {
    let head = file
        .get(..64)
        .ok_or_else(|| bad("the file is shorter than a .sai2 header"))?;
    if &head[0..16] != MAGIC {
        return Err(bad("this is not a PaintTool SAI 2 file"));
    }
    let size = file.len() as u64;
    let count = u32_at(head, 0x20)? as usize;
    if count > MAX_TOC_ENTRIES || 64 + count as u64 * 16 > size {
        return Err(bad("the table of contents is damaged"));
    }
    let table = &file[64..64 + count * 16];
    let raw: Vec<([u8; 4], u32, u64)> = table
        .as_chunks::<16>()
        .0
        .iter()
        .map(|c| {
            (
                [c[0], c[1], c[2], c[3]],
                u32::from_le_bytes([c[4], c[5], c[6], c[7]]),
                u64::from_le_bytes([c[8], c[9], c[10], c[11], c[12], c[13], c[14], c[15]]),
            )
        })
        .collect();
    let mut offsets: Vec<u64> = raw.iter().map(|e| e.2).collect();
    offsets.push(size);
    offsets.sort_unstable();
    let mut entries = Vec::with_capacity(raw.len());
    for (tag, id, offset) in raw {
        if offset >= size {
            return Err(bad("a block lies outside the file"));
        }
        // the block ends where the next one (by offset) starts
        let next = offsets[offsets.partition_point(|&o| o <= offset)];
        entries.push(Entry {
            tag,
            id,
            offset: offset as usize,
            len: (next - offset) as usize,
        });
    }
    // up to 100000×100000 like SAI 2 itself; callers decide what they accept
    let (w, h) = (u32_at(head, 0x14)?, u32_at(head, 0x18)?);
    if !(1..=MAX_SAI_SIDE).contains(&w) || !(1..=MAX_SAI_SIDE).contains(&h) {
        return Err(bad("the canvas size is invalid"));
    }
    let mut index = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        index.entry((e.tag, e.id)).or_insert(i);
    }
    let mut layers = Vec::new();
    for e in entries.iter().filter(|e| &e.tag == b"layr") {
        if e.len as u64 > MAX_LAYER_RECORD_BYTES {
            return Err(bad("a layer record is too large"));
        }
        layers.push(parse_layer(e.data(file))?);
    }
    Ok(Sai2Info {
        width: w,
        height: h,
        bg_code: head[0x11],
        bg_color: [head[0x38], head[0x39], head[0x3a]],
        flags: [head[0x12], head[0x13]],
        resolution: u32_at(head, 0x1C)?,
        effect_tag: [head[0x3C], head[0x3D], head[0x3E], head[0x3F]],
        active_grid: u32_at(head, 0x30)?,
        current_layer: u32_at(head, 0x24)?,
        active_symmetry: u32_at(head, 0x34)?,
        active_pers: u32_at(head, 0x28)?,
        entries,
        layers,
        index,
    })
}
