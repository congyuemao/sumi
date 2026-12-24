//! sumi's own lossless document snapshot, for recovery points.
//!
//! Unlike `.sai2` (14-bit channels), a snapshot keeps
//! the document exactly: 15-bit pixels, f32 mask values, layer ids, the next
//! id, the selection and everything kept from a `.sai2` file. Replaying the
//! commands recorded after a snapshot therefore gives the same document as
//! the session that recorded them, including legacy in-memory layer IDs.
//!
//! Layout: `SUMISNP1`, u32 length + JSON description of the document (the
//! layer tree and properties; pixel data refers to blobs by number), u32
//! blob count, u64 length of each blob, then the blobs (each deflated).
//! Blobs are compressed in parallel.
//!
//! After 1.1.2 the file ends with `CRC1` and the CRC-32 of everything before
//! it. Earlier versions ignore what follows the last blob, so they still read
//! such files, and files without the check are still read here. Deflate has
//! no check of its own: without this, a damaged sector could come back as a
//! wrong picture instead of an error.

use std::cell::Cell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::Arc;

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde::{Deserialize, Serialize};
use sumi_core::document::MAX_LAYERS;
use sumi_core::layer::LayerProps;
use sumi_core::linework::{Linework, LineworkKind};
use sumi_core::selection::Mask;
use sumi_core::tile::{Px16, TILE, Tile, TileKey};
use sumi_core::{
    CanvasBackground, Color, DocFileExtra, Document, EffectColor, FileExtra, Foreign, Layer,
    LayerId, LayerMask, RawBlock, VectorKind,
};

use crate::{Error, Result, bad};

/// How much of the journal a checkpoint contains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct JournalEnd {
    pub entries: usize,
    /// The same in bytes. Counting lines goes wrong when damage before that
    /// point took line ends away. Not in checkpoints up to 1.1.2.
    pub bytes: Option<u64>,
}

const MAGIC: &[u8; 8] = b"SUMISNP1";
const CHECK: &[u8; 4] = b"CRC1";
const MAX_BLOBS: usize = 1 << 22;
const MAX_DEPTH: usize = 64;
const MAX_META: usize = 256 * 1024 * 1024;

/// Decoded bytes any snapshot may hold, plus [`DECODED_PER_FILE_BYTE`] per
/// byte of the file. Deflate cannot expand data more than about 1032:1, so a
/// snapshot sumi wrote never reaches this, however large the painting;
/// only a forged one (a small file claiming a huge document) does.
const BASE_DECODED: usize = 2 * 1024 * 1024 * 1024;
const DECODED_PER_FILE_BYTE: usize = 1100;

/// Pixel data waiting to be written.
enum Source<'a> {
    Tile(&'a Tile),
    Mask(&'a [f32]),
    Bytes(&'a [u8]),
    /// Data made for the snapshot (a pen layer's objects).
    Owned(Vec<u8>),
}

impl Source<'_> {
    /// Writes the bytes [`Self::bytes`] lists to `out` without collecting
    /// them first: borrowed data goes as it is, pixel values through a small
    /// buffer. Deflate's output does not depend on how its input is split.
    fn write_to(&self, out: &mut impl Write) -> std::io::Result<()> {
        fn by_chunks<const N: usize>(
            out: &mut impl Write,
            values: impl Iterator<Item = [u8; N]>,
        ) -> std::io::Result<()> {
            let mut buf = Vec::with_capacity(8192);
            for v in values {
                buf.extend(v);
                if buf.len() >= 8192 {
                    out.write_all(&buf)?;
                    buf.clear();
                }
            }
            out.write_all(&buf)
        }
        match self {
            Source::Tile(t) => by_chunks(out, t.raw().iter().flatten().map(|c| c.to_le_bytes())),
            Source::Mask(m) => by_chunks(out, m.iter().map(|v| v.to_le_bytes())),
            Source::Bytes(b) => out.write_all(b),
            Source::Owned(b) => out.write_all(b),
        }
    }

    /// The bytes a blob holds, little-endian (the reference for
    /// [`Self::write_to`]).
    #[cfg(test)]
    fn bytes(&self) -> Vec<u8> {
        match self {
            Source::Tile(t) => {
                let mut v = Vec::with_capacity(TILE * TILE * 8);
                for p in t.raw() {
                    for c in p {
                        v.extend(c.to_le_bytes());
                    }
                }
                v
            }
            Source::Mask(m) => m.iter().flat_map(|v| v.to_le_bytes()).collect(),
            Source::Bytes(b) => b.to_vec(),
            Source::Owned(b) => b.clone(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct TileRef {
    x: i32,
    y: i32,
    blob: usize,
}

#[derive(Serialize, Deserialize)]
struct BlockRef {
    tag: [u8; 4],
    blob: usize,
}

#[derive(Serialize, Deserialize)]
struct MaskNode {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    blocks: Vec<BlockRef>,
    enabled: bool,
    flags: [u8; 4],
    tiles: Vec<TileRef>,
}

#[derive(Serialize, Deserialize)]
struct ForeignNode {
    kind: VectorKind,
    tag: [u8; 4],
    blocks: Vec<BlockRef>,
}

#[derive(Serialize, Deserialize)]
struct LayerNode {
    id: LayerId,
    props: LayerProps,
    tiles: Vec<TileRef>,
    mask: Option<MaskNode>,
    children: Option<Vec<LayerNode>>,
    foreign: Option<ForeignNode>,
    /// A pen / shape layer's objects in `.sai2` form (tag `liwk` / `shap`).
    #[serde(default)]
    linework: Option<BlockRef>,
    #[serde(default)]
    text: Option<BlockRef>,
    #[serde(default)]
    grid: Option<sumi_core::persgrid::PerspectiveGrid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pers: Option<BlockRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    symm: Option<BlockRef>,
    nested: Vec<BlockRef>,
    blocks: Vec<BlockRef>,
    bits: [u8; 3],
}

#[derive(Serialize, Deserialize)]
struct DocNode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    journal_entries: Option<usize>,
    /// Where in the journal the line after those entries starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    journal_bytes: Option<u64>,
    // Optional old sumi application state. Never emit it in a new snapshot.
    #[serde(default, skip_serializing)]
    ruler: Option<serde_json::Value>,
    #[serde(default, skip_serializing)]
    symmetry: Option<serde_json::Value>,
    width: u32,
    height: u32,
    background: Option<Color>,
    #[serde(default)]
    canvas_background: Option<CanvasBackground>,
    resolution: u32,
    effect_color: EffectColor,
    next_id: LayerId,
    #[serde(default)]
    current_layer: LayerId,
    // 0.5 snapshots already carry this ID. Earlier ones have no active native ruler.
    #[serde(default)]
    active_symmetry: LayerId,
    selection: Vec<TileRef>,
    flags: [u8; 2],
    doc_blocks: Vec<(BlockRef, u32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mask_ids: Vec<LayerId>,
    layers: Vec<LayerNode>,
}

struct Writer<'a> {
    sources: Vec<Source<'a>>,
}

impl<'a> Writer<'a> {
    fn blob(&mut self, s: Source<'a>) -> usize {
        self.sources.push(s);
        self.sources.len() - 1
    }

    fn tiles(&mut self, tiles: &'a HashMap<TileKey, Tile>) -> Vec<TileRef> {
        let mut keys: Vec<&TileKey> = tiles.keys().collect();
        keys.sort_unstable();
        keys.into_iter()
            .map(|k| TileRef {
                x: k.0,
                y: k.1,
                blob: self.blob(Source::Tile(&tiles[k])),
            })
            .collect()
    }

    fn mask(&mut self, m: &'a Mask) -> Vec<TileRef> {
        let mut keys: Vec<&TileKey> = m.tiles.keys().collect();
        keys.sort_unstable();
        keys.into_iter()
            .map(|k| TileRef {
                x: k.0,
                y: k.1,
                blob: self.blob(Source::Mask(&m.tiles[k])),
            })
            .collect()
    }

    fn blocks(&mut self, blocks: &'a [RawBlock]) -> Vec<BlockRef> {
        blocks
            .iter()
            .map(|b| BlockRef {
                tag: b.tag,
                blob: self.blob(Source::Bytes(&b.data)),
            })
            .collect()
    }

    fn layer(&mut self, l: &'a Layer) -> LayerNode {
        LayerNode {
            id: l.id,
            props: l.props.clone(),
            tiles: self.tiles(&l.tiles),
            mask: l.mask.as_ref().map(|m| MaskNode {
                enabled: m.enabled,
                flags: m.flags,
                tiles: self.mask(&m.hide),
                blocks: self.blocks(&m.blocks),
            }),
            children: l
                .children
                .as_ref()
                .map(|c| c.iter().map(|c| self.layer(c)).collect()),
            foreign: l.foreign.as_ref().map(|f| ForeignNode {
                kind: f.kind,
                tag: f.tag,
                blocks: self.blocks(&f.blocks),
            }),
            grid: l.grid.as_deref().cloned(),
            pers: l.pers.as_ref().map(|r| BlockRef {
                tag: *b"pers",
                blob: self.blob(Source::Owned(r.to_bytes())),
            }),
            symm: l.symm.as_ref().map(|r| BlockRef {
                tag: *b"symm",
                blob: self.blob(Source::Owned(r.to_bytes())),
            }),
            text: l.text.as_ref().map(|t| BlockRef {
                tag: *b"text",
                blob: self.blob(Source::Owned(sumi_core::text::to_bytes(t))),
            }),
            linework: l.linework.as_ref().map(|w| BlockRef {
                tag: match w.kind {
                    LineworkKind::Ink => *b"liwk",
                    LineworkKind::Shape => *b"shap",
                },
                blob: self.blob(Source::Owned(w.to_file())),
            }),
            nested: self.blocks(&l.file_extra.nested),
            blocks: self.blocks(&l.file_extra.blocks),
            bits: l.file_extra.bits,
        }
    }
}

fn deflate(source: &Source) -> Vec<u8> {
    let mut e = DeflateEncoder::new(Vec::new(), Compression::fast());
    // writing into a Vec cannot fail
    let _ = source.write_to(&mut e);
    e.finish().unwrap_or_default()
}

/// Encode `doc` as a snapshot.
pub fn encode(doc: &Document) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    Encoded::new(doc, None)?.write_to(&mut out)?;
    Ok(out)
}

/// A snapshot with its blobs compressed, ready to be written. History
/// writes it straight into the file instead of joining it into one buffer
/// first (which held the compressed data twice).
pub(crate) struct Encoded {
    meta: Vec<u8>,
    packed: Vec<Vec<u8>>,
    /// One index per logical blob. The file still contains every blob, in
    /// the original order, even when multiple tiles share one pixel buffer.
    order: Vec<usize>,
}

impl Encoded {
    /// Whether [`decode`] will accept this snapshot of `doc`. History calls
    /// it before it relies on one: a snapshot that cannot be read back must
    /// be a write error the user hears of now, not a surprise after a crash.
    /// Checks everything the reader checks except the pixel data, which has
    /// no way to be refused.
    pub(crate) fn check_readable(&self, doc: &Document) -> Result<()> {
        if self.meta.len() > MAX_META {
            return Err(bad("snapshot: metadata exceeds 256 MiB"));
        }
        if self.order.len() > MAX_BLOBS {
            return Err(bad("snapshot: too many blobs (maximum 4194304)"));
        }
        // Also catches numbers JSON cannot hold (NaN is written as null).
        let node: DocNode =
            serde_json::from_slice(&self.meta).map_err(|e| bad(format!("snapshot: {e}")))?;
        validate_layers(&node.layers, 1, &mut 0)?;
        Document::new(node.width, node.height, node.background)
            .map_err(|e| Error::Unsupported(e.to_string()))?;
        for l in doc.walk() {
            if let Some(t) = &l.text
                && sumi_core::text::parse(&sumi_core::text::to_bytes(t)).is_none()
            {
                return Err(bad("snapshot: invalid text layer"));
            }
            if let Some(r) = &l.pers
                && sumi_core::persruler::PerspectiveRuler::parse(&r.to_bytes()).is_none()
            {
                return Err(bad("snapshot: invalid perspective ruler"));
            }
            if let Some(r) = &l.symm
                && sumi_core::symmruler::SymmetryRuler::parse(&r.to_bytes()).is_none()
            {
                return Err(bad("snapshot: invalid symmetry ruler"));
            }
            if let Some(w) = &l.linework {
                Linework::from_file(&w.to_file(), w.kind)
                    .map_err(|e| bad(format!("snapshot: pen layer: {e}")))?;
            }
        }
        Ok(())
    }

    /// The snapshot's bytes in file order: magic, metadata length and
    /// metadata, blob count, blob lengths, the blobs, then the check.
    pub(crate) fn write_to(&self, out: &mut impl Write) -> std::io::Result<()> {
        let mut crc = flate2::Crc::new();
        let mut head = Vec::with_capacity(16 + self.meta.len() + 8 * self.order.len());
        head.extend(MAGIC);
        head.extend((self.meta.len() as u32).to_le_bytes());
        head.extend(&self.meta);
        head.extend((self.order.len() as u32).to_le_bytes());
        for &i in &self.order {
            head.extend((self.packed[i].len() as u64).to_le_bytes());
        }
        crc.update(&head);
        out.write_all(&head)?;
        for &i in &self.order {
            crc.update(&self.packed[i]);
            out.write_all(&self.packed[i])?;
        }
        out.write_all(CHECK)?;
        out.write_all(&crc.sum().to_le_bytes())
    }

    pub(crate) fn new(doc: &Document, journal: Option<JournalEnd>) -> Result<Encoded> {
        let mut w = Writer {
            sources: Vec::new(),
        };
        let layers = doc.layers.iter().map(|l| w.layer(l)).collect();
        let selection = w.mask(doc.selection());
        let doc_blocks = doc
            .file_extra
            .blocks
            .iter()
            .map(|(b, id)| {
                (
                    BlockRef {
                        tag: b.tag,
                        blob: w.blob(Source::Bytes(&b.data)),
                    },
                    *id,
                )
            })
            .collect();
        let node = DocNode {
            journal_entries: journal.map(|j| j.entries),
            journal_bytes: journal.and_then(|j| j.bytes),
            ruler: None,
            symmetry: None,
            width: doc.width,
            height: doc.height,
            background: doc.background,
            canvas_background: Some(doc.canvas_background()),
            resolution: doc.resolution,
            effect_color: doc.effect_color,
            next_id: doc.next_id(),
            current_layer: doc.file_extra.current_layer,
            active_symmetry: doc.active_symmetry_ruler().map_or(0, |l| l.id),
            selection,
            flags: doc.file_extra.flags,
            doc_blocks,
            mask_ids: doc.file_extra.mask_ids.clone(),
            layers,
        };
        let meta = serde_json::to_vec(&node).map_err(|e| bad(e.to_string()))?;
        // A fill (or a duplicated layer) can share many immutable tiles.
        // Buffer identities are valid only during this borrow of the document.
        let mut order = Vec::with_capacity(w.sources.len());
        let mut pixels = HashMap::new();
        let mut next = 0;
        w.sources.retain(|s| {
            let index = match s {
                Source::Tile(t) => *pixels.entry(t.pixels_id()).or_insert(next),
                _ => next,
            };
            order.push(index);
            let unique = index == next;
            next += usize::from(unique);
            unique
        });
        drop(pixels);
        // Compress only the distinct sources on all cores.
        let n = w.sources.len();
        let mut packed: Vec<Vec<u8>> = vec![Vec::new(); n];
        let threads = crate::threads().clamp(1, n.max(1));
        let chunk = n.div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            for (src, out) in w.sources.chunks(chunk).zip(packed.chunks_mut(chunk)) {
                scope.spawn(move || {
                    for (s, o) in src.iter().zip(out.iter_mut()) {
                        *o = deflate(s);
                    }
                });
            }
        });
        Ok(Encoded {
            meta,
            packed,
            order,
        })
    }
}

struct Reader<'a> {
    blobs: Vec<&'a [u8]>,
    remaining: Cell<usize>,
}

impl Reader<'_> {
    /// A blob of any size: a block kept from a `.sai2` file can be as large
    /// as that file. The budget for the whole snapshot still stops a forged
    /// one. (A limit of its own here once made sumi write snapshots it then
    /// refused to read; see also [`Encoded::check_readable`].)
    fn raw(&self, i: usize) -> Result<Vec<u8>> {
        self.limited_raw(i, usize::MAX - 1)
    }

    fn limited_raw(&self, i: usize, expected: usize) -> Result<Vec<u8>> {
        let b = self
            .blobs
            .get(i)
            .ok_or_else(|| bad("snapshot: missing blob"))?;
        let mut out = Vec::new();
        let limit = expected.min(self.remaining.get());
        DeflateDecoder::new(*b)
            .take(limit as u64 + 1)
            .read_to_end(&mut out)
            .map_err(|e| bad(format!("snapshot: {e}")))?;
        if out.len() > limit {
            return Err(bad("snapshot: decompressed blob exceeds size limit"));
        }
        self.remaining.set(self.remaining.get() - out.len());
        Ok(out)
    }

    fn tile(&self, i: usize) -> Result<Tile> {
        let b = self.limited_raw(i, TILE * TILE * 8)?;
        if b.len() != TILE * TILE * 8 {
            return Err(bad("snapshot: a tile has the wrong size"));
        }
        let px: Box<[Px16]> = b
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| {
                [
                    u16::from_le_bytes([c[0], c[1]]),
                    u16::from_le_bytes([c[2], c[3]]),
                    u16::from_le_bytes([c[4], c[5]]),
                    u16::from_le_bytes([c[6], c[7]]),
                ]
            })
            .collect();
        Ok(Tile::from_raw(px))
    }

    fn tiles(&self, refs: &[TileRef]) -> Result<HashMap<TileKey, Tile>> {
        // Solid fills compress to a few KiB. Compare complete deflate streams,
        // never just hashes. Bound the lookup and skip noisy image payloads.
        let mut shared: HashMap<&[u8], Tile> = HashMap::new();
        let mut tiles = HashMap::new();
        for r in refs {
            let blob = *self
                .blobs
                .get(r.blob)
                .ok_or_else(|| bad("snapshot: missing blob"))?;
            let tile = if blob.len() > 16 * 1024 {
                self.tile(r.blob)?
            } else if let Some(tile) = shared.get(blob) {
                // The file limit counts logical pixels even on a cache hit.
                self.remaining.set(
                    self.remaining
                        .get()
                        .checked_sub(TILE * TILE * 8)
                        .ok_or_else(|| bad("snapshot: decompressed blob exceeds size limit"))?,
                );
                tile.clone()
            } else {
                let tile = self.tile(r.blob)?;
                if shared.len() < 64 {
                    shared.insert(blob, tile.clone());
                }
                tile
            };
            tiles.insert((r.x, r.y), tile);
        }
        Ok(tiles)
    }

    fn mask(&self, refs: &[TileRef]) -> Result<Mask> {
        let mut m = Mask::new();
        for r in refs {
            let b = self.limited_raw(r.blob, TILE * TILE * 4)?;
            if b.len() != TILE * TILE * 4 {
                return Err(bad("snapshot: a mask tile has the wrong size"));
            }
            let v: Box<[f32]> = b
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect();
            m.tiles.insert((r.x, r.y), v);
        }
        Ok(m)
    }

    fn blocks(&self, refs: &[BlockRef]) -> Result<Vec<RawBlock>> {
        refs.iter()
            .map(|r| {
                Ok(RawBlock {
                    tag: r.tag,
                    data: Arc::from(self.raw(r.blob)?),
                })
            })
            .collect()
    }

    fn layer(&self, n: LayerNode) -> Result<Layer> {
        let mut l = Layer::new(n.id, "");
        l.props = n.props;
        l.tiles = self.tiles(&n.tiles)?;
        l.mask = match n.mask {
            Some(m) => Some(LayerMask {
                hide: Arc::new(self.mask(&m.tiles)?),
                blocks: self.blocks(&m.blocks)?,
                enabled: m.enabled,
                flags: m.flags,
            }),
            None => None,
        };
        l.children = match n.children {
            Some(c) => Some(
                c.into_iter()
                    .map(|c| self.layer(c))
                    .collect::<Result<_>>()?,
            ),
            None => None,
        };
        l.foreign = match n.foreign {
            Some(f) => Some(Foreign {
                kind: f.kind,
                tag: f.tag,
                blocks: self.blocks(&f.blocks)?,
            }),
            None => None,
        };
        l.grid = n.grid.map(Arc::new);
        if let Some(r) = n.pers {
            let ruler = sumi_core::persruler::PerspectiveRuler::parse(&self.raw(r.blob)?)
                .ok_or_else(|| bad("snapshot: invalid perspective ruler"))?;
            l.attach_perspective_ruler(Arc::new(ruler));
        }
        l.text = match n.text {
            Some(r) => Some(Arc::new(
                sumi_core::text::parse(&self.raw(r.blob)?)
                    .ok_or_else(|| bad("snapshot: invalid text layer"))?,
            )),
            None => None,
        };
        l.linework = match n.linework {
            Some(r) => {
                let kind = if &r.tag == b"shap" {
                    LineworkKind::Shape
                } else {
                    LineworkKind::Ink
                };
                let w = Linework::from_file(&self.raw(r.blob)?, kind)
                    .map_err(|e| bad(format!("snapshot: pen layer: {e}")))?;
                Some(Arc::new(w))
            }
            None => None,
        };
        l.file_extra = FileExtra {
            nested: self.blocks(&n.nested)?,
            blocks: self.blocks(&n.blocks)?,
            bits: n.bits,
        };
        if let Some(r) = n.symm {
            let ruler = sumi_core::symmruler::SymmetryRuler::parse(&self.raw(r.blob)?)
                .ok_or_else(|| bad("snapshot: invalid symmetry ruler"))?;
            l.attach_symmetry_ruler(Arc::new(ruler));
        } else if let Some(foreign) = l.foreign.as_mut().filter(|f| f.tag == *b"symm") {
            // Versions through 0.5 stored native symmetry rows as opaque data.
            foreign.kind = VectorKind::SymmetryRuler;
            if let Some(i) = foreign.blocks.iter().position(|b| b.tag == *b"symm")
                && let Some(ruler) =
                    sumi_core::symmruler::SymmetryRuler::parse(&foreign.blocks[i].data)
            {
                foreign.blocks.remove(i);
                let mut others = std::mem::take(&mut foreign.blocks);
                others.append(&mut l.file_extra.blocks);
                l.file_extra.blocks = others;
                l.attach_symmetry_ruler(Arc::new(ruler));
            }
        }
        Ok(l)
    }
}

/// Decode a snapshot made by [`encode`].
pub fn decode(bytes: &[u8]) -> Result<Document> {
    decode_document(bytes, false).map(|(doc, _)| doc)
}

/// Replay skips obsolete app guides to preserve recorded layer allocations.
pub(crate) fn decode_for_replay(bytes: &[u8]) -> Result<(Document, Option<JournalEnd>)> {
    decode_document(bytes, true)
}

/// Refuse a snapshot file whose check does not match. Whoever reads one from
/// disk calls this first; [`decode`] does not, as it also takes snapshots
/// changed on purpose (tests make old layouts that way). The check is looked for at the end of
/// the file and not after the last blob, because a damaged length table would
/// put that somewhere else. A file without one is from 1.1.2 or earlier.
pub(crate) fn verify_check(bytes: &[u8]) -> Result<()> {
    if let Some((body, tail)) = bytes.split_last_chunk::<8>()
        && tail[..4] == CHECK[..]
    {
        let mut crc = flate2::Crc::new();
        crc.update(body);
        if crc.sum().to_le_bytes() != tail[4..] {
            return Err(bad("snapshot: the file is damaged"));
        }
    }
    Ok(())
}

/// Whether the file is complete and unchanged as far as that shows without
/// decoding it.
pub(crate) fn looks_whole(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC) && verify_check(bytes).is_ok()
}

/// The number of journal entries in a checkpoint file, read from its first
/// bytes (`journal_entries` is the first field of the metadata). `None` for
/// other snapshots, and for old checkpoints, which kept it in a file beside
/// them. Listing sessions asks this of each one, so it must stay cheap.
pub(crate) fn journal_entries(file: impl Read) -> Option<usize> {
    let mut head = Vec::new();
    file.take(64).read_to_end(&mut head).ok()?;
    let digits = head
        .strip_prefix(MAGIC)?
        .get(4..)?
        .strip_prefix(b"{\"journal_entries\":")?;
    let end = digits.iter().position(|b| !b.is_ascii_digit())?;
    std::str::from_utf8(&digits[..end]).ok()?.parse().ok()
}

fn decode_document(bytes: &[u8], replay: bool) -> Result<(Document, Option<JournalEnd>)> {
    let take = |o: usize, n: usize| {
        let end = o
            .checked_add(n)
            .ok_or_else(|| bad("snapshot: offset overflow"))?;
        bytes
            .get(o..end)
            .ok_or_else(|| bad("snapshot: the file is cut short"))
    };
    if take(0, 8)? != MAGIC {
        return Err(bad("not a sumi snapshot"));
    }
    let u32_at = |o: usize| -> Result<usize> {
        let b = take(o, 4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let meta_len = u32_at(8)?;
    if meta_len > MAX_META {
        return Err(bad("snapshot: metadata exceeds 256 MiB"));
    }
    let meta = take(12, meta_len)?;
    let mut o = 12usize
        .checked_add(meta_len)
        .ok_or_else(|| bad("snapshot: offset overflow"))?;
    let n = u32_at(o)?;
    if n > MAX_BLOBS {
        return Err(bad("snapshot: too many blobs (maximum 4194304)"));
    }
    o = o
        .checked_add(4)
        .ok_or_else(|| bad("snapshot: offset overflow"))?;
    let table_size = n
        .checked_mul(8)
        .ok_or_else(|| bad("snapshot: length table overflow"))?;
    let table = take(o, table_size)?;
    o = o
        .checked_add(table_size)
        .ok_or_else(|| bad("snapshot: offset overflow"))?;
    let length = |b: &[u8; 8]| {
        usize::try_from(u64::from_le_bytes(*b)).map_err(|_| bad("snapshot: blob length overflow"))
    };
    // Validate every entry, including their sum, before allocating the blob table.
    let mut end = o;
    for b in table.as_chunks::<8>().0 {
        end = end
            .checked_add(length(b)?)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(|| bad("snapshot: invalid blob lengths"))?;
    }
    let node: DocNode = serde_json::from_slice(meta).map_err(|e| bad(format!("snapshot: {e}")))?;
    validate_layers(&node.layers, 1, &mut 0)?;
    let mut blobs = Vec::with_capacity(n);
    for b in table.as_chunks::<8>().0 {
        let len = length(b)?;
        blobs.push(take(o, len)?);
        o += len;
    }
    let r = Reader {
        blobs,
        remaining: Cell::new(
            BASE_DECODED.saturating_add(bytes.len().saturating_mul(DECODED_PER_FILE_BYTE)),
        ),
    };
    let mut doc = Document::new(node.width, node.height, node.background)
        .map_err(|e| Error::Unsupported(e.to_string()))?;
    if let Some(background) = node.canvas_background {
        doc.set_canvas_background(background);
    }
    doc.layers = node
        .layers
        .into_iter()
        .map(|l| r.layer(l))
        .collect::<Result<_>>()?;
    doc.resolution = node.resolution;
    doc.effect_color = node.effect_color;
    doc.file_extra = DocFileExtra {
        mask_ids: node.mask_ids,
        current_layer: node.current_layer,
        blocks: node
            .doc_blocks
            .iter()
            .map(|(b, id)| {
                Ok((
                    RawBlock {
                        tag: b.tag,
                        data: Arc::from(r.raw(b.blob)?),
                    },
                    *id,
                ))
            })
            .collect::<Result<_>>()?,
        flags: node.flags,
    };
    doc.restore_selection(Arc::new(r.mask(&node.selection)?));
    doc.set_next_id(node.next_id);
    let mut active = node.active_symmetry;
    doc.for_each_layer_mut(|row| {
        if row.is_symmetry_ruler() {
            row.props.visible = active != 0 && row.id == active;
            if row.props.visible {
                active = 0;
            }
        }
    });
    if let Some(state) = node.ruler
        && state
            .get("kind")
            .and_then(|kind| kind.get("Perspective"))
            .is_some()
    {
        if replay {
            eprintln!(
                "sumi: ignored an old perspective ruler in the recovery snapshot, to keep the journal's layer ids and undo order"
            );
        } else if let Err(reason) = import_legacy_ruler(&mut doc, state) {
            eprintln!("sumi: ignored an old perspective ruler ({reason})");
        }
    }
    if !replay && let Some(state) = node.symmetry {
        if let Ok(old) = serde_json::from_value::<sumi_core::symmetry::Symmetry>(state)
            && doc.walk().len() < MAX_LAYERS
            && doc.next_id() < u32::MAX - 1
        {
            let active = doc.active_symmetry_ruler().is_none();
            let ruler = sumi_core::symmruler::SymmetryRuler::from_symmetry(old);
            let mut layer = Layer::new(doc.alloc_id(), sumi_core::names::symmetry_ruler());
            layer.attach_symmetry_ruler(Arc::new(ruler));
            layer.props.visible = active;
            doc.layers.push(layer);
        } else {
            eprintln!("sumi: ignored an invalid old symmetry ruler, or one in a full canvas");
        }
    }
    let journal = node.journal_entries.map(|entries| JournalEnd {
        entries,
        bytes: node.journal_bytes,
    });
    Ok((doc, journal))
}

/// Sumi compatibility: the old application stored finite canvas VPs directly.
/// Construct the native guide lines through them and verify the intersections.
fn import_legacy_ruler(
    doc: &mut Document,
    state: serde_json::Value,
) -> std::result::Result<(), &'static str> {
    use sumi_core::{persgrid::Axis, persruler::PerspectiveRuler};
    #[derive(Deserialize)]
    struct Legacy {
        kind: LegacyKind,
        vp: [[f32; 2]; 3],
        visible: bool,
        placed: bool,
        ignore: bool,
    }
    #[derive(Deserialize)]
    enum LegacyKind {
        Perspective(u32),
    }
    let old: Legacy = serde_json::from_value(state).map_err(|_| "incomplete ruler data")?;
    let LegacyKind::Perspective(points @ 1..=3) = old.kind else {
        return Err("invalid number of vanishing points");
    };
    let [green, blue, red] = old.vp.map(|p| p.map(f64::from));
    let mut ruler = PerspectiveRuler::new(points, green, 1.);
    if points > 1 {
        let dx = blue[0] - green[0];
        let dy = blue[1] - green[1];
        let span = dx.hypot(dy);
        if span < 1e-3 {
            return Err("the green and blue vanishing points are too close to find the horizon");
        }
        ruler.angle = dy.atan2(dx);
        // The horizontal baseline contains green and blue. The perpendicular
        // baseline must pass through red for a three-point ruler.
        let origin_x = if points == 3 {
            ruler.to_local(red)[0]
        } else {
            span / 2.
        };
        ruler.offset = ruler.to_canvas([origin_x, 0.]);
        let c = [0., span / 2.];
        let a = [-origin_x / 2., c[1] / 2.];
        let b = [(span - origin_x) / 2., c[1] / 2.];
        let upper = |p: [f64; 2]| {
            if points == 3 {
                [p[0] / 2., (p[1] + ruler.to_local(red)[1]) / 2.]
            } else {
                [p[0], -c[1]]
            }
        };
        ruler.controls = [a, b, c, upper(a), upper(b)];
    }
    for (axis, expected) in [(Axis::Green, green), (Axis::Blue, blue), (Axis::Red, red)]
        .into_iter()
        .take(points as usize)
    {
        let [x, y, w] = ruler.vanishing(axis);
        // Allow sub-micropixel roundoff at zero as well as the old f32 precision.
        let same =
            |actual: f64, old: f64| (actual - old).abs() < 1e-6 || actual as f32 == old as f32;
        if w != 1. || !same(x, expected[0]) || !same(y, expected[1]) {
            return Err("the control lines can't restore the original vanishing points");
        }
    }
    if doc.walk().len() >= MAX_LAYERS || doc.next_id() >= u32::MAX - 1 {
        return Err("no free layer id or position");
    }
    let active = old.visible
        && old.placed
        && !old.ignore
        && !doc
            .walk()
            .iter()
            .any(|l| l.is_perspective_ruler() && l.props.visible);
    let mut layer = Layer::new(doc.alloc_id(), sumi_core::names::perspective_ruler());
    layer.attach_perspective_ruler(Arc::new(ruler));
    layer.props.visible = active;
    doc.layers.push(layer);
    Ok(())
}

fn validate_layers(layers: &[LayerNode], depth: usize, count: &mut usize) -> Result<()> {
    if !layers.is_empty() && depth > MAX_DEPTH {
        return Err(bad("snapshot: layer tree exceeds depth 64"));
    }
    *count = count
        .checked_add(layers.len())
        .filter(|&n| n <= MAX_LAYERS)
        .ok_or_else(|| bad(format!("snapshot: too many layers (maximum {MAX_LAYERS})")))?;
    for layer in layers {
        if let Some(children) = &layer.children {
            validate_layers(children, depth + 1, count)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(meta: &[u8], count: u32, lengths: &[u64], payload: &[u8]) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        bytes.extend((meta.len() as u32).to_le_bytes());
        bytes.extend(meta);
        bytes.extend(count.to_le_bytes());
        for len in lengths {
            bytes.extend(len.to_le_bytes());
        }
        bytes.extend(payload);
        bytes
    }

    fn metadata() -> Vec<u8> {
        let bytes = encode(&Document::new(1, 1, None).unwrap()).unwrap();
        let len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        bytes[12..12 + len].to_vec()
    }

    fn with_metadata(bytes: Vec<u8>, change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let n = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let mut meta: serde_json::Value = serde_json::from_slice(&bytes[12..12 + n]).unwrap();
        change(&mut meta);
        let meta = serde_json::to_vec(&meta).unwrap();
        let mut old = MAGIC.to_vec();
        old.extend((meta.len() as u32).to_le_bytes());
        old.extend(meta);
        old.extend(&bytes[12 + n..]);
        old
    }

    fn snapshot_with_ruler(state: serde_json::Value) -> Vec<u8> {
        let mut doc = Document::new(8, 8, None).unwrap();
        doc.layers[0].set_pixel(3, 5, [1., 0., 0., 1.]);
        with_metadata(encode(&doc).unwrap(), |meta| meta["ruler"] = state)
    }

    #[test]
    fn old_tab_symmetry_migrates_on_open_and_preserves_ids_during_replay() {
        let doc = Document::new(8, 8, None).unwrap();
        let old = with_metadata(encode(&doc).unwrap(), |meta| {
            meta["symmetry"] = serde_json::json!({
                "kind": "point", "center": [3.25, 5.75], "angle": 0.25,
                "divisions": 4, "mirror": false
            });
        });
        let migrated = decode(&old).unwrap();
        let row = migrated.active_symmetry_ruler().unwrap();
        let ruler = row.symm.as_ref().unwrap();
        assert_eq!(row.id, doc.next_id());
        assert_eq!(ruler.center, [3.25, 5.75]);
        assert_eq!(ruler.divisions, 4);
        assert!(!ruler.mirror);
        let replayed = decode_for_replay(&old).unwrap().0;
        assert_eq!(replayed.layers.len(), 1);
        assert_eq!(replayed.next_id(), doc.next_id());
        let resaved = encode(&migrated).unwrap();
        let n = u32::from_le_bytes(resaved[8..12].try_into().unwrap()) as usize;
        let meta: serde_json::Value = serde_json::from_slice(&resaved[12..12 + n]).unwrap();
        assert!(meta.get("symmetry").is_none());
    }

    #[test]
    fn old_foreign_symmetry_snapshot_upgrades_existing_row_and_uses_old_active_id() {
        let mut doc = Document::new(8, 8, None).unwrap();
        let id = doc.alloc_id();
        let mut row = Layer::new(id, "旧对称尺");
        let ruler = sumi_core::symmruler::SymmetryRuler::new([1., 2.]);
        row.foreign = Some(Foreign {
            kind: VectorKind::Other,
            tag: *b"symm",
            blocks: vec![
                RawBlock {
                    tag: *b"symm",
                    data: Arc::from(ruler.to_bytes()),
                },
                RawBlock {
                    tag: *b"more",
                    data: Arc::from([3, 2, 1, 0]),
                },
            ],
        });
        row.props.visible = false;
        doc.layers.push(row);
        let bytes = with_metadata(encode(&doc).unwrap(), |meta| {
            meta["active_symmetry"] = id.into()
        });
        for restored in [decode(&bytes), decode_for_replay(&bytes).map(|r| r.0)] {
            let restored = restored.unwrap();
            let active = restored.active_symmetry_ruler().unwrap();
            assert_eq!(active.id, id);
            assert_eq!(active.symm.as_deref(), Some(&ruler));
            assert_eq!(active.file_extra.blocks.len(), 1);
            assert_eq!(active.file_extra.blocks[0].tag, *b"more");
            assert_eq!(restored.next_id(), doc.next_id());
        }
        let no_pointer = with_metadata(bytes.clone(), |meta| {
            meta.as_object_mut().unwrap().remove("active_symmetry");
            meta["layers"][1]["props"]["visible"] = true.into();
        });
        assert!(
            decode(&no_pointer)
                .unwrap()
                .active_symmetry_ruler()
                .is_none()
        );
        // Old layouts could assign layer ID 1. It stays 1 in memory (the
        // .sai2 writer gives it a legal number), with its references.
        let old_ids = with_metadata(bytes, |meta| {
            meta["layers"][1]["id"] = 1.into();
            meta["active_symmetry"] = 1.into();
            meta["current_layer"] = 1.into();
        });
        for restored in [decode(&old_ids), decode_for_replay(&old_ids).map(|r| r.0)] {
            let restored = restored.unwrap();
            assert_eq!(restored.active_symmetry_ruler().unwrap().id, 1);
            assert_eq!(restored.file_extra.current_layer, 1);
        }
    }

    #[test]
    fn reads_legacy_ruler_metadata_without_retargeting_history() {
        use sumi_core::persgrid::Axis;
        let vp = [[0., -14.], [110., 48.], [7., 159.]];
        for points in 1..=3 {
            let old = snapshot_with_ruler(serde_json::json!({
                "kind": {"Perspective": points}, "vp": vp, "visible": true,
                "placed": true, "ignore": false, "guide": null
            }));
            let doc = decode(&old).unwrap();
            assert_eq!(doc.layers.len(), 2);
            assert_eq!(doc.layers[0].pixel(3, 5), [1., 0., 0., 1.]);
            assert_eq!(doc.layers[0].id, 2);
            assert!(doc.layers[1].props.visible);
            let r = doc.layers[1].pers.as_ref().unwrap();
            assert_eq!(r.points, points);
            for (axis, [ex, ey]) in [Axis::Green, Axis::Blue, Axis::Red]
                .into_iter()
                .zip(vp)
                .take(points as usize)
            {
                let [x, y, w] = r.vanishing(axis);
                assert!(w == 1. && (x - ex).abs() < 1e-8 && (y - ey).abs() < 1e-8);
            }
            let saved = crate::save_bytes(&doc).unwrap();
            let reopened = crate::load_bytes(&saved).unwrap();
            assert_eq!(reopened.doc.layers[1].pers.as_ref(), Some(r));
            let (recovered, _) = decode_for_replay(&old).unwrap();
            assert_eq!(recovered.next_id(), 3);
            assert_eq!(recovered.layers[0].pixel(3, 5), [1., 0., 0., 1.]);
            assert_eq!(recovered.layers.len(), 1);
            assert_eq!(recovered.layers[0].id, 2);
        }
    }

    #[test]
    fn invalid_legacy_geometry_keeps_the_document() {
        let old = snapshot_with_ruler(serde_json::json!({
            "kind": {"Perspective": 2}, "vp": [[2,4], [2,4], [2,4]],
            "placed": true, "visible": true, "ignore": false
        }));
        let doc = decode(&old).unwrap();
        assert_eq!(doc.layers[0].pixel(3, 5), [1., 0., 0., 1.]);
        assert_eq!(doc.layers.len(), 1);
        assert_eq!(doc.next_id(), 3);
    }

    #[test]
    fn rejects_blob_counts_and_entire_length_table_before_allocation() {
        let meta = metadata();
        for bytes in [
            file(&meta, u32::MAX, &[], &[]),
            file(&meta, MAX_BLOBS as u32, &[], &[]),
            file(&meta, 2, &[1, u64::MAX], &[0]),
            file(&meta, 2, &[1, 2], &[0, 0]),
        ] {
            assert!(decode(&bytes).is_err());
        }
        let mut bytes = MAGIC.to_vec();
        bytes.extend(u32::MAX.to_le_bytes());
        assert!(decode(&bytes).unwrap_err().to_string().contains("metadata"));
    }

    #[test]
    fn blobs_compress_the_same_written_in_pieces_as_whole() {
        // noisy values so deflate's matches cross the 8 KiB pieces
        let mut seed = 0x9e37_79b9_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let raw: Box<[Px16]> = (0..TILE * TILE)
            .map(|i| {
                let n = next();
                let a = if i % 7 == 0 { 0 } else { (n >> 17) as u16 };
                [
                    (n & 0x7fff) as u16 % (a + 1),
                    3,
                    (n >> 8) as u16 % (a + 1),
                    a,
                ]
            })
            .collect();
        let tile = Tile::from_raw(raw);
        let mask: Vec<f32> = (0..TILE * TILE)
            .map(|i| {
                if i % 5 == 0 {
                    -0.0
                } else {
                    (next() % 1000) as f32 / 999.0
                }
            })
            .collect();
        let odd: Vec<u8> = (0..20_001).map(|_| next() as u8).collect();
        for source in [
            Source::Tile(&tile),
            Source::Mask(&mask),
            Source::Bytes(&odd),
            Source::Owned(odd.clone()),
        ] {
            let mut written = Vec::new();
            source.write_to(&mut written).unwrap();
            assert_eq!(written, source.bytes());
            let mut whole = DeflateEncoder::new(Vec::new(), Compression::fast());
            whole.write_all(&source.bytes()).unwrap();
            assert_eq!(deflate(&source), whole.finish().unwrap());
        }
    }

    #[test]
    fn shared_fill_keeps_file_bytes_and_logical_decode_budget() {
        let mut doc = Document::new(768, 256, None).unwrap();
        let tile = Tile::filled([0.25, 0.0, 0.5, 1.0]);
        let mut edit = tile.clone();
        edit.raw_mut()[20] = [1, 2, 3, 4];
        doc.layers[0]
            .tiles
            .extend([((0, 0), tile.clone()), ((1, 0), edit), ((2, 0), tile)]);
        let encoded = Encoded::new(&doc, None).unwrap();
        assert_eq!(encoded.packed.len(), 2);
        let bytes = encode(&doc).unwrap();
        // A physically independent tile must serialize identically.
        let _ = doc.layers[0].tiles.get_mut(&(2, 0)).unwrap().raw_mut();
        assert_eq!(Encoded::new(&doc, None).unwrap().packed.len(), 3);
        assert_eq!(bytes, encode(&doc).unwrap());
        let mut restored = decode(&bytes).unwrap();
        let tiles = &mut restored.layers[0].tiles;
        assert_eq!(*tiles, doc.layers[0].tiles);
        assert!(tiles[&(0, 0)].shares_pixels(&tiles[&(2, 0)]));
        tiles.get_mut(&(0, 0)).unwrap().raw_mut()[0] = [0; 4];
        assert_eq!(tiles[&(2, 0)], doc.layers[0].tiles[&(2, 0)]);
        let reader = Reader {
            blobs: vec![&encoded.packed[0]],
            remaining: Cell::new(TILE * TILE * 16 - 1),
        };
        let refs = [0, 1].map(|x| TileRef { x, y: 0, blob: 0 });
        assert!(reader.tiles(&refs).is_err());
        reader.remaining.set(TILE * TILE * 16);
        assert_eq!(reader.tiles(&refs).unwrap().len(), 2);
        assert_eq!(reader.remaining.get(), 0);
    }

    #[test]
    fn deflate_bombs_stop_at_tile_mask_and_shared_limits() {
        let packed = deflate(&Source::Owned(vec![0; TILE * TILE * 8 + 1]));
        let reader = Reader {
            blobs: vec![&packed],
            remaining: Cell::new(BASE_DECODED),
        };
        assert!(reader.tile(0).is_err());
        assert!(
            reader
                .mask(&[TileRef {
                    x: 0,
                    y: 0,
                    blob: 0
                }])
                .is_err()
        );
        reader.remaining.set(1024);
        assert!(
            reader
                .raw(0)
                .unwrap_err()
                .to_string()
                .contains("size limit")
        );
        let packed = deflate(&Source::Bytes(&[0; 8]));
        let reader = Reader {
            blobs: vec![&packed],
            remaining: Cell::new(8),
        };
        assert_eq!(reader.raw(0).unwrap().len(), 8);
        assert!(reader.raw(0).is_err());
    }

    #[test]
    fn rejects_excess_layers_and_deep_layer_trees() {
        let mut doc = Document::new(1, 1, None).unwrap();
        doc.layers = (0..=MAX_LAYERS)
            .map(|id| Layer::new(id as LayerId, ""))
            .collect();
        assert!(
            decode(&encode(&doc).unwrap())
                .unwrap_err()
                .to_string()
                .contains("too many layers")
        );
        let mut layer = Layer::new(1, "");
        for _ in 0..MAX_DEPTH {
            layer = Layer::folder(1, "", vec![layer]);
        }
        doc.layers = vec![layer];
        assert!(decode(&encode(&doc).unwrap()).is_err());
    }
}
