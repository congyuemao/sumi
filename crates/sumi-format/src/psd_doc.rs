//! Photoshop PSD / PSB export and import: sumi's layer tree to and from the
//! plain structures of [`crate::psd`].
//!
//! Compatible with the PSD files PaintTool SAI 2 writes and reads:
//!
//! - raster layers and folders: name, pixels, opacity, visibility, blend
//!   mode, clipping, the four locks (`lspf`), masks on layers **and
//!   folders**, pass-through, open/closed;
//! - SAI's fill modes (Shade … Burn/Dodge, Hard Mix, Difference) as the
//!   Photoshop key with `tsly` = 0 and the opacity in `iOpa`; plain `hMix`
//!   / `diff` are the [TS] modes;
//! - pen, shape and text layers as their drawn pixels (SAI reads each
//!   layer's raster too); they come back as raster layers;
//! - layer effects (paper texture, fringe, binary color) are not written,
//!   neither by SAI; rulers and perspective grids are left out;
//! - an opaque paper becomes a bottom "背景" layer and comes back as the
//!   paper color; the print resolution travels in resource 0x03ED.
//!
//! Without a paper layer an opened PSD gets white paper, as before.

use std::collections::{BTreeMap, HashMap, hash_map::Entry};
use std::io::{BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sumi_core::document::{MAX_DEPTH, MAX_LAYERS};
use sumi_core::layer::{LayerMask, LayerProps};
use sumi_core::notice::Lost;
use sumi_core::selection::to_rgba8;
use sumi_core::tile::{Tile, TileKey};
use sumi_core::{Color, Document, Layer, Notice, TILE};

use crate::psd::{self, PsdGroup, PsdImage, PsdLayer, PsdMask, PsdNode};
use crate::{Error, Loaded, Result};

mod merged;

/// PSD's side limit; larger canvases need PSB.
pub const PSD_MAX_SIDE: u32 = 30_000;

/// Encode `doc` as PSD (`big = false`) or PSB. Returns the bytes and notes
/// about what was lost.
pub fn psd_bytes(doc: &Document, big: bool) -> Result<(Vec<u8>, Vec<Notice>)> {
    let mut output = Cursor::new(Vec::new());
    let notes = write_document(doc, big, &mut output)?;
    Ok((output.into_inner(), notes))
}

fn export_error(e: psd::PsdError) -> Error {
    match e {
        psd::PsdError::Io(e) => Error::Io(e),
        e => Error::Unsupported(e.to_string()),
    }
}

fn check_canvas(doc: &Document, big: bool) -> Result<()> {
    let (format, limit) = if big {
        ("PSB", 300_000)
    } else {
        ("PSD", PSD_MAX_SIDE)
    };
    if doc.width == 0 || doc.height == 0 {
        return Err(sumi_core::Notice::FormatEmpty { format }.into());
    }
    if doc.width > limit || doc.height > limit {
        return Err(sumi_core::Notice::FormatTooLarge { format, max: limit }.into());
    }
    Ok(())
}

/// Write directly into the same-directory temporary file. Only a successful
/// flush replaces the old image.
pub fn save_psd(doc: &Document, path: &Path, big: bool) -> Result<Vec<Notice>> {
    check_canvas(doc, big)?;
    let mut notes = Vec::new();
    crate::write_atomic_result(path, |file| {
        let mut out = BufWriter::with_capacity(256 * 1024, file);
        notes = write_document(doc, big, &mut out)?;
        Ok(out.flush()?)
    })?;
    Ok(notes)
}

/// Source samples for a single channel in a tile-height band.
enum ChannelTile<'a> {
    Paint(&'a Tile),
    Mask(&'a [f32]),
}

impl ChannelTile<'_> {
    fn sample(&self, x: usize, y: usize, c: usize) -> u8 {
        match self {
            Self::Paint(tile) => to_rgba8(tile.get(x, y))[c],
            Self::Mask(hide) => ((1.0 - hide[y * TILE + x].clamp(0.0, 1.0)) * 255.0).round() as u8,
        }
    }
}

pub(crate) fn write_document(
    doc: &Document,
    big: bool,
    out: &mut (impl Write + Seek),
) -> Result<Vec<Notice>> {
    let mut merged = merged::Merged::new(32 * 1024 * 1024);
    write_with_merged(doc, big, out, |id, put| merged.plane(doc, id, put))
}

fn write_with_merged(
    doc: &Document,
    big: bool,
    out: &mut (impl Write + Seek),
    mut merged: impl FnMut(usize, &mut psd::PutRow<'_>) -> psd::Res<()>,
) -> Result<Vec<Notice>> {
    check_canvas(doc, big)?;
    let mut notes = Vec::new();
    let mut sources = Vec::new();
    let image = PsdImage {
        width: doc.width,
        height: doc.height,
        layers: nodes(&doc.layers, &mut notes, &mut sources)?,
        composite: Vec::new(),
        background: doc.background.map(|c| c.0),
        resolution: Some(doc.resolution),
        display_units: doc.file_extra.flags,
    };
    psd::encode_to(&image, big, out, |plane, put| {
        // Paper and divider records are emitted directly by the codec.
        // Only the merged planes have no layer index here.
        let Some(index) = plane.layer else {
            return merged(plane.id as usize, put);
        };
        let l = sources[index];
        let keys: Vec<_> = if plane.id == -2 {
            l.mask
                .as_ref()
                .unwrap()
                .hide
                .tiles
                .keys()
                .copied()
                .collect()
        } else {
            l.tiles.keys().copied().collect()
        };
        let mut bands = BTreeMap::<i32, Vec<i32>>::new();
        for (kx, ky) in keys {
            bands.entry(ky).or_default().push(kx);
        }
        let [top, left, bottom, right] = plane.rect;
        let width = (right - left) as usize;
        let t = TILE as i32;
        let c = if plane.id == -1 {
            3
        } else {
            plane.id.max(0) as usize
        };
        let mut y = top;
        while y < bottom {
            let ky = y.div_euclid(t);
            let height = (bottom - y).min(t - y.rem_euclid(t)) as usize;
            if width > 0
                && let Some(xs) = bands.get(&ky)
            {
                let mut band = vec![plane.default; width * height];
                for &kx in xs {
                    let tile_x = i64::from(kx) * i64::from(t);
                    let lo = i64::from(left).max(tile_x);
                    let hi = i64::from(right).min(tile_x + i64::from(t));
                    if lo >= hi {
                        continue;
                    }
                    let key = (kx, ky);
                    let tile = if plane.id == -2 {
                        ChannelTile::Mask(&l.mask.as_ref().unwrap().hide.tiles[&key])
                    } else {
                        ChannelTile::Paint(&l.tiles[&key])
                    };
                    for row in 0..height {
                        let ty = y.rem_euclid(t) as usize + row;
                        let at = row * width + (lo - i64::from(left)) as usize;
                        for (col, dst) in band[at..at + (hi - lo) as usize].iter_mut().enumerate() {
                            let tx = (lo - tile_x) as usize + col;
                            *dst = tile.sample(tx, ty, c);
                        }
                    }
                }
                for row in band.chunks_exact(width) {
                    put(psd::Row::Samples(row))?;
                }
            } else {
                for _ in 0..height {
                    put(psd::Row::Blank)?;
                }
            }
            y += height as i32;
        }
        Ok(())
    })
    .map_err(export_error)?;
    Ok(notes)
}

/// Read a PSD or PSB file.
pub fn load_psd(path: &Path) -> Result<Loaded> {
    load_from(&mut BufReader::new(std::fs::File::open(path)?))
}

pub fn load_psd_bytes(bytes: &[u8]) -> Result<Loaded> {
    if prefers_sparse(bytes) {
        load_sparse(&mut Cursor::new(bytes))
    } else {
        load_dense(bytes)
    }
}

fn prefers_sparse(header: &[u8]) -> bool {
    header.len() >= 22 && header.starts_with(b"8BPS") && {
        let height = u32::from_be_bytes(header[14..18].try_into().unwrap());
        let width = u32::from_be_bytes(header[18..22].try_into().unwrap());
        u64::from(width) * u64::from(height) > sumi_core::io::MAX_IMAGE_PIXELS as u64
    }
}

fn load_from(input: &mut (impl Read + Seek)) -> Result<Loaded> {
    let mut header = [0; 22];
    input
        .read_exact(&mut header)
        .map_err(|e| malformed(e.into()))?;

    input.seek(SeekFrom::Start(0))?;
    // Existing public psd::decode returns a dense RGBA image. Large layered
    // documents instead decode straight into their sparse native tiles.
    if prefers_sparse(&header) {
        return load_sparse(input);
    }
    let mut bytes = Vec::new();
    input.read_to_end(&mut bytes)?;
    load_dense(&bytes)
}

fn load_dense(bytes: &[u8]) -> Result<Loaded> {
    load_dense_within(bytes, psd::decoded_budget(bytes.len()))
}

/// `budget`: bytes of paint and mask tiles the document may take. The decoder
/// has limits of its own, but they count the pixels of the layer rectangles.
/// Tiles are 256 px squares, so thin or scattered layers take many times
/// that, and a mask that hides everything outside its rectangle fills the
/// canvas however small the rectangle is.
fn load_dense_within(bytes: &[u8], mut budget: usize) -> Result<Loaded> {
    let image = psd::decode_for_document(bytes).map_err(malformed)?;
    let paper = image.background.map_or(Color::WHITE, Color);
    let mut doc = Document::new(image.width, image.height, Some(paper))
        .map_err(|e| Error::Unsupported(e.to_string()))?;
    doc.file_extra.flags = image.display_units;
    if let Some(res) = image.resolution.filter(|&r| r > 0) {
        doc.resolution = res;
    }
    doc.layers.clear();
    let mut warnings = Vec::new();
    check_tree(
        image.layers.iter().map(count_nodes).sum(),
        image.layers.iter().map(node_depth).max().unwrap_or(0),
    )?;
    let layers = import(&image.layers, &mut doc, &mut warnings, &mut budget).map_err(malformed)?;
    doc.layers = layers;
    if doc.layers.is_empty() {
        let id = doc.alloc_id();
        doc.layers.push(Layer::new(id, sumi_core::names::layer(1)));
    }
    Ok(Loaded { doc, warnings })
}

/// [`Error::Malformed`] says "not a valid .sai2 file", so a Photoshop file's
/// problems go out under their own wording.
fn malformed(e: psd::PsdError) -> Error {
    match e {
        psd::PsdError::Io(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            invalid("the file is cut short")
        }
        psd::PsdError::Io(e) => Error::Io(e),
        e => Error::Unsupported(e.to_string()),
    }
}

fn invalid(what: &str) -> Error {
    Error::Unsupported(psd::PsdError::Format(what.into()).to_string())
}

/// PSD allows more layers and deeper folders than a sumi document may have.
/// Past these limits the document would open but could not be saved as
/// `.sai2`, and its recovery data could not be read back after a crash.
/// `depth`: how many folders the deepest layer is in.
fn check_tree(layers: usize, depth: usize) -> Result<()> {
    if layers > MAX_LAYERS {
        return Err(sumi_core::Notice::TooManyLayers { max: MAX_LAYERS }.into());
    }
    if depth > MAX_DEPTH {
        return Err(Error::Unsupported(format!(
            "folders can be nested at most {MAX_DEPTH} levels deep (as in SAI)"
        )));
    }
    Ok(())
}

// The decoder stops at 127 nested groups, which bounds the recursion.
fn count_nodes(node: &PsdNode) -> usize {
    match node {
        PsdNode::Layer(_) => 1,
        PsdNode::Group(g) => 1 + g.children.iter().map(count_nodes).sum::<usize>(),
    }
}

fn node_depth(node: &PsdNode) -> usize {
    match node {
        PsdNode::Layer(_) => 0,
        PsdNode::Group(g) => g
            .children
            .iter()
            .map(|c| 1 + node_depth(c))
            .max()
            .unwrap_or(0),
    }
}

const PAINT_TILE: usize = TILE * TILE * size_of::<sumi_core::tile::Px16>();
const MASK_TILE: usize = TILE * TILE * size_of::<f32>();

/// Charge the actual destination allocation; blank channels and empty space
/// between tiles consume no import budget.
fn charge_tile(remaining: &mut usize, bytes: usize) -> psd::Res<()> {
    *remaining = remaining.checked_sub(bytes).ok_or_else(|| {
        psd::PsdError::Unsupported(
            "decoded paint and mask tiles exceed import memory budget".into(),
        )
    })?;
    Ok(())
}

fn load_sparse(input: &mut (impl Read + Seek)) -> Result<Loaded> {
    let table = psd::layer_table(input).map_err(malformed)?;
    let mut doc = Document::new(table.width, table.height, Some(Color::WHITE))
        .map_err(|e| Error::Unsupported(e.to_string()))?;
    doc.file_extra.flags = table.display_units;
    if let Some(r) = table.resolution.filter(|&r| r > 0) {
        doc.resolution = r;
    }
    let mut budget = sumi_core::io::MAX_IMAGE_PIXELS * std::mem::size_of::<sumi_core::tile::Px16>();
    let mut stack = vec![Vec::new()];
    let mut layers = 0;
    let mut warnings = Vec::new();
    for (index, entry) in table.entries.iter().enumerate() {
        let m = &entry.meta;
        if m.section == 3 {
            if stack.len() >= 128 {
                return Err(Error::Unsupported("more than 127 nested groups".into()));
            }
            stack.push(Vec::new());
            continue;
        }
        if index == 0
            && m.section == 0
            && m.rect == [0, 0, table.height as i32, table.width as i32]
            && entry.planes.iter().all(|p| !p.is_merged() && p.id != -1)
            && let Some(rgb) = uniform_paper(input, &table, entry).map_err(malformed)?
        {
            doc.background = Some(Color(rgb));
            continue;
        }
        let id = doc.alloc_id();
        // Checked before the pixels are read. Neither the markers that end a
        // folder nor the paper get here: they do not become layers.
        layers += 1;
        let inside = stack
            .len()
            .saturating_sub(if m.section == 0 { 1 } else { 2 });
        check_tree(layers, inside)?;
        let mut layer = match m.section {
            1 | 2 if stack.len() > 1 => Layer::folder(id, m.name.clone(), stack.pop().unwrap()),
            0 => Layer::new(id, m.name.clone()),
            _ => return Err(invalid("invalid group structure")),
        };
        if m.section != 0 {
            layer.props.open = m.section == 1;
        }
        layer.props.pass_through = m.section != 0 && m.blend.is_none();
        layer.props.blend = m.blend.unwrap_or_default();
        layer.props.opacity = f32::from(m.opacity) / 255.0;
        layer.props.visible = m.flags & 2 == 0;
        layer.props.clipping = m.clipping;
        layer.props.locks = psd::lspf_locks(m.locks);
        if m.section == 0 {
            read_paint(input, &table, entry, &mut layer, &mut budget).map_err(malformed)?;
            // rect: top, left, bottom, right
            let [top, left, bottom, right] = m.rect.map(i64::from);
            if right > left
                && (top < 0
                    || left < 0
                    || bottom > i64::from(doc.height)
                    || right > i64::from(doc.width))
            {
                warnings.push(Notice::PixelsOutsideKept {
                    layer: m.name.clone(),
                });
            }
        }
        if let Some((rect, default, flags)) = m.mask
            && let Some(&p) = entry.planes.iter().find(|p| p.id == -2)
        {
            layer.mask = Some(
                read_sparse_mask(input, &table, p, rect, default, flags, &mut budget)
                    .map_err(malformed)?,
            );
        }
        stack.last_mut().unwrap().push(layer);
    }
    if stack.len() != 1 {
        return Err(invalid("unclosed group"));
    }
    let layers = stack.pop().unwrap();
    if !layers.is_empty() {
        doc.layers = layers;
    }
    Ok(Loaded { doc, warnings })
}

fn uniform_paper(
    input: &mut (impl Read + Seek),
    table: &psd::LayerTable,
    entry: &psd::LayerEntry,
) -> psd::Res<Option<[u8; 3]>> {
    let mut rgb = [0; 3];
    for id in 0..if table.gray { 1 } else { 3 } {
        let Some(&p) = entry.planes.iter().find(|p| p.id == id) else {
            return Ok(None);
        };
        let mut first = None;
        let mut uniform = true;
        table.rows(input, p, entry.meta.rect, |_, row| {
            match row {
                psd::SampleRow::Uniform(v) if *first.get_or_insert(v) == v => (),
                _ => uniform = false,
            }
            Ok(())
        })?;
        if !uniform {
            return Ok(None);
        }
        rgb[id as usize] = first.unwrap_or(0);
    }
    Ok(Some(if table.gray { [rgb[0]; 3] } else { rgb }))
}

fn read_paint(
    input: &mut (impl Read + Seek),
    table: &psd::LayerTable,
    entry: &psd::LayerEntry,
    layer: &mut Layer,
    budget: &mut usize,
) -> psd::Res<()> {
    let rect = entry.meta.rect;
    let [top, left, bottom, right] = rect;
    let opacity = entry.planes.iter().find(|p| p.id == -1);
    // Every tile under a plane without transparency must exist. Reject an
    // over-budget opaque raster before actually filling the import budget.
    if opacity.is_none() && right > left && bottom > top {
        let t = TILE as i32;
        let cols = (right - 1).div_euclid(t) - left.div_euclid(t) + 1;
        let rows = (bottom - 1).div_euclid(t) - top.div_euclid(t) + 1;
        if (cols as u64) * (rows as u64) * PAINT_TILE as u64 > *budget as u64 {
            return Err(psd::PsdError::Unsupported(
                "opaque paint exceeds import memory budget".into(),
            ));
        }
    }
    let mut alpha = |y: i32, row: psd::SampleRow<'_>| {
        if matches!(row, psd::SampleRow::Uniform(0)) {
            return Ok(());
        }
        for (kx, ox, xs) in spans(left, (right - left) as usize) {
            if xs.clone().all(|i| row.at(i) == 0) {
                continue;
            }
            let key = (kx, y.div_euclid(TILE as i32));
            let tile = match layer.tiles.entry(key) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => {
                    charge_tile(budget, PAINT_TILE)?;
                    e.insert(Tile::transparent())
                }
            };
            let idx = y.rem_euclid(TILE as i32) as usize * TILE + ox;
            // Preserve the straight alpha byte until all color planes have
            // arrived; quantise once in the same float order as import_pixels.
            for (px, i) in tile.raw_mut()[idx..][..xs.len()].iter_mut().zip(xs) {
                px[3] = u16::from(row.at(i));
            }
        }
        Ok(())
    };
    if let Some(&p) = opacity {
        table.rows(input, p, rect, alpha)?;
    } else {
        for y in top..bottom {
            alpha(y, psd::SampleRow::Uniform(255))?;
        }
    }
    let mut bands = BTreeMap::<i32, Vec<i32>>::new();
    for &(kx, ky) in layer.tiles.keys() {
        bands.entry(ky).or_default().push(kx);
    }
    for id in 0..if table.gray { 1 } else { 3 } {
        let Some(&p) = entry.planes.iter().find(|p| p.id == id) else {
            if right == left || top == bottom {
                continue;
            }
            return Err(psd::PsdError::Format("missing color channel".into()));
        };
        table.rows(input, p, rect, |y, row| {
            if matches!(row, psd::SampleRow::Uniform(0)) {
                return Ok(());
            }
            let ky = y.div_euclid(TILE as i32);
            if let Some(xs) = bands.get(&ky) {
                for &kx in xs {
                    let tile = layer.tiles.get_mut(&(kx, ky)).unwrap().raw_mut();
                    let base = i64::from(kx) * TILE as i64;
                    let lo = base.max(i64::from(left));
                    let hi = (base + TILE as i64).min(i64::from(right));
                    let at = y.rem_euclid(TILE as i32) as usize * TILE + (lo - base) as usize;
                    for (i, px) in tile[at..at + (hi - lo) as usize].iter_mut().enumerate() {
                        let af = f32::from(px[3]) / 255.0;
                        let v = f32::from(row.at((lo - i64::from(left)) as usize + i));
                        let premul = sumi_core::tile::quantize([v / 255.0 * af, 0.0, 0.0, af])[0];
                        if table.gray {
                            px[..3].fill(premul);
                        } else {
                            px[id as usize] = premul;
                        }
                    }
                }
            }
            Ok(())
        })?;
    }
    for tile in layer.tiles.values_mut() {
        for px in tile.raw_mut() {
            px[3] = sumi_core::tile::quantize([0.0, 0.0, 0.0, f32::from(px[3]) / 255.0])[3];
        }
    }
    Ok(())
}

fn read_sparse_mask(
    input: &mut (impl Read + Seek),
    table: &psd::LayerTable,
    plane: psd::Channel,
    rect: [i32; 4],
    default: u8,
    flags: u8,
    budget: &mut usize,
) -> psd::Res<LayerMask> {
    let enabled = flags & 2 == 0;
    let mut mask = LayerMask {
        enabled,
        flags: [1, u8::from(enabled), u8::from(flags & 1 == 0), 0],
        ..LayerMask::default()
    };
    let hide = mask.hide_mut();
    mask_outside(hide, table.width, table.height, rect, default, budget)?;
    let [_, left, _, right] = rect;
    table.rows(input, plane, rect, |y, row| {
        mask_row(hide, left, y, (right - left) as usize, row, budget)
    })?;
    Ok(mask)
}

// ---- export ----

fn opacity8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Effects SAI does not write to PSD either (its writer has no block for
/// them and reads only the layer's own raster).
fn effect_note(p: &LayerProps, notes: &mut Vec<Notice>) {
    let mut lost = Vec::new();
    if p.paper.is_some() {
        lost.push(Lost::PaperTexture);
    }
    if p.fringe.is_some() {
        lost.push(Lost::WatercolorEdge);
    }
    if p.binary.is_some() {
        lost.push(Lost::Binarize);
    }
    if !lost.is_empty() {
        notes.push(Notice::NotExported {
            layer: p.name.clone(),
            lost,
        });
    }
}

fn nodes<'a>(
    layers: &'a [Layer],
    notes: &mut Vec<Notice>,
    sources: &mut Vec<&'a Layer>,
) -> Result<Vec<PsdNode>> {
    let mut out = Vec::new();
    for l in layers {
        let p = &l.props;
        if let Some(children) = &l.children {
            effect_note(p, notes);
            out.push(PsdNode::Group(PsdGroup {
                name: p.name.clone(),
                opacity: opacity8(p.opacity),
                blend: (!p.pass_through).then_some(p.blend),
                visible: p.visible,
                open: p.open,
                clipping: p.clipping,
                locks: p.locks,
                mask: l.mask.as_ref().map(export_mask).transpose()?,
                children: nodes(children, notes, sources)?,
            }));
            sources.push(l);
            continue;
        }
        if l.grid.is_some() {
            continue;
        }
        if l.linework.is_some() || l.text.is_some() {
            // The tiles hold what the objects draw, as SAI's layer raster.
            notes.push(Notice::ExportedAsPixels {
                layer: p.name.clone(),
            });
        } else if l.foreign.is_some() {
            notes.push(Notice::LayerSkipped {
                layer: p.name.clone(),
            });
            continue;
        }
        effect_note(p, notes);
        let (left, top, width, height) =
            sample_bounds(l.tiles.iter().map(|(&key, t)| (key, t.raw())), |p| p[3] > 0)?;
        sources.push(l);
        out.push(PsdNode::Layer(PsdLayer {
            name: p.name.clone(),
            left,
            top,
            width,
            height,
            rgba: Vec::new(),
            opacity: opacity8(p.opacity),
            blend: p.blend,
            visible: p.visible,
            clipping: p.clipping,
            locks: p.locks,
            mask: l.mask.as_ref().map(export_mask).transpose()?,
        }));
    }
    Ok(out)
}

/// Bounds of explicit paint or mask samples, including off-canvas tiles.
fn sample_bounds<'a, T: 'a>(
    tiles: impl Iterator<Item = (TileKey, &'a [T])>,
    nonzero: impl Fn(&T) -> bool,
) -> Result<(i32, i32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    for ((kx, ky), samples) in tiles {
        for (i, px) in samples.iter().enumerate() {
            if nonzero(px) {
                let x = i64::from(kx) * TILE as i64 + (i % TILE) as i64;
                let y = i64::from(ky) * TILE as i64 + (i / TILE) as i64;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x0 > x1 {
        return Ok((0, 0, 0, 0));
    }
    let err = |_| Error::Unsupported("PSD layer rectangle overflow".into());
    Ok((
        i32::try_from(x0).map_err(err)?,
        i32::try_from(y0).map_err(err)?,
        u32::try_from(x1 - x0 + 1).map_err(err)?,
        u32::try_from(y1 - y0 + 1).map_err(err)?,
    ))
}

/// A sumi mask (how much is hidden) as a PSD mask (255 = visible) over the
/// full range of hidden pixels; outside, nothing is hidden.
fn export_mask(m: &LayerMask) -> Result<PsdMask> {
    let (left, top, width, height) = sample_bounds(
        m.hide.tiles.iter().map(|(&key, t)| (key, t.as_ref())),
        |v| *v > 0.0,
    )?;
    Ok(PsdMask {
        left,
        top,
        width,
        height,
        data: Vec::new(),
        default: 255,
        enabled: m.enabled,
        // SAI writes bit 0 as the inverse of its third lmsk flag byte.
        relative: m.flags[2] == 0,
    })
}

// ---- import ----

fn import(
    nodes: &[PsdNode],
    doc: &mut Document,
    warnings: &mut Vec<Notice>,
    budget: &mut usize,
) -> psd::Res<Vec<Layer>> {
    let mut out = Vec::new();
    for n in nodes {
        match n {
            PsdNode::Group(g) => {
                let children = import(&g.children, doc, warnings, budget)?;
                let id = doc.alloc_id();
                let mut f = Layer::folder(id, g.name.clone(), children);
                f.props.opacity = f32::from(g.opacity) / 255.0;
                f.props.visible = g.visible;
                f.props.open = g.open;
                f.props.clipping = g.clipping;
                f.props.locks = g.locks;
                f.mask = g
                    .mask
                    .as_ref()
                    .map(|m| import_mask(m, doc.width, doc.height, budget))
                    .transpose()?;
                match g.blend {
                    Some(b) => f.props.blend = b,
                    None => f.props.pass_through = true,
                }
                out.push(f);
            }
            PsdNode::Layer(p) => {
                let id = doc.alloc_id();
                let mut l = Layer::new(id, p.name.clone());
                l.props.opacity = f32::from(p.opacity) / 255.0;
                l.props.visible = p.visible;
                l.props.blend = p.blend;
                l.props.clipping = p.clipping;
                l.props.locks = p.locks;
                l.tiles = import_pixels(p, budget)?;
                if let Some(m) = &p.mask {
                    l.mask = Some(import_mask(m, doc.width, doc.height, budget)?);
                }
                let (left, top) = (i64::from(p.left), i64::from(p.top));
                if p.width > 0
                    && (left < 0
                        || top < 0
                        || left + p.width as i64 > i64::from(doc.width)
                        || top + p.height as i64 > i64::from(doc.height))
                {
                    warnings.push(Notice::PixelsOutsideKept {
                        layer: p.name.clone(),
                    });
                }
                out.push(l);
            }
        }
    }
    Ok(out)
}

/// Split an off-canvas interval at tile boundaries. Advance in source
/// coordinates so a right edge near i32::MAX never rounds up past it.
/// Each item gives tile index, offset within the tile, and source range.
fn spans(origin: i32, length: usize) -> impl Iterator<Item = (i32, usize, std::ops::Range<usize>)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        if at == length {
            return None;
        }
        let x = origin + at as i32;
        let offset = x.rem_euclid(TILE as i32) as usize;
        let start = at;
        at += (length - at).min(TILE - offset);
        Some((x.div_euclid(TILE as i32), offset, start..at))
    })
}

/// Straight RGBA8 at (left, top) as premultiplied tiles.
fn import_pixels(p: &PsdLayer, budget: &mut usize) -> psd::Res<HashMap<TileKey, Tile>> {
    let mut tiles = HashMap::new();
    let pixels = p.rgba.as_chunks::<4>().0;
    let width = p.width as usize;
    for (ky, oy, ys) in spans(p.top, p.height as usize) {
        for (kx, ox, xs) in spans(p.left, width) {
            // A fully transparent tile is neither allocated nor charged.
            // A nonzero 8-bit alpha stays nonzero when quantized to u16.
            let mut tile = None;
            for (dy, y) in ys.clone().enumerate() {
                let src = &pixels[y * width..][xs.clone()];
                if src.iter().all(|p| p[3] == 0) {
                    continue;
                }
                if tile.is_none() {
                    charge_tile(budget, PAINT_TILE)?;
                    tile = Some(Tile::transparent());
                }
                let start = (oy + dy) * TILE + ox;
                let dst = &mut tile.as_mut().unwrap().raw_mut()[start..][..src.len()];
                for (d, &[r, g, b, a]) in dst.iter_mut().zip(src) {
                    let af = f32::from(a) / 255.0;
                    let c = |v: u8| f32::from(v) / 255.0 * af;
                    *d = sumi_core::tile::quantize([c(r), c(g), c(b), af]);
                }
            }
            if let Some(tile) = tile {
                tiles.insert((kx, ky), tile);
            }
        }
    }
    Ok(tiles)
}

/// A PSD mask (255 = visible) as a sumi mask over the canvas.
fn import_mask(m: &PsdMask, width: u32, height: u32, budget: &mut usize) -> psd::Res<LayerMask> {
    // SAI keeps the enabled switch and flag bit 0 in lmsk bytes 1 and 2.
    let mut mask = LayerMask {
        enabled: m.enabled,
        flags: [1, u8::from(m.enabled), u8::from(!m.relative), 0],
        ..LayerMask::default()
    };
    let hide = mask.hide_mut();
    let (left, top) = (m.left, m.top);
    let (right, bottom) = (left + m.width as i32, top + m.height as i32);
    mask_outside(
        hide,
        width,
        height,
        [top, left, bottom, right],
        m.default,
        budget,
    )?;
    let stride = m.width as usize;
    for (row, y) in (top..bottom).enumerate() {
        let data = &m.data[row * stride..][..stride];
        mask_row(hide, left, y, stride, psd::SampleRow::Values(data), budget)?;
    }
    Ok(mask)
}

/// A default applies only on canvas, while the rectangle itself may
/// extend beyond it. Both readers must charge a shared edge tile once.
fn mask_outside(
    hide: &mut sumi_core::selection::Mask,
    width: u32,
    height: u32,
    [top, left, bottom, right]: [i32; 4],
    default: u8,
    budget: &mut usize,
) -> psd::Res<()> {
    let outside = 1.0 - f32::from(default) / 255.0;
    if outside > 0.0 {
        // Tile by tile: a pixel at a time, looking its tile up, takes minutes
        // for a file of many layers with such masks.
        let t = TILE as i32;
        let (w, h) = (width as i32, height as i32);
        let (cols, rows) = ((w + t - 1) / t, (h + t - 1) / t);
        for (tx, ty) in (0..rows).flat_map(|y| (0..cols).map(move |x| (x, y))) {
            let (x0, y0) = (tx * t, ty * t);
            let (x1, y1) = ((x0 + t).min(w), (y0 + t).min(h));
            if left <= x0 && x1 <= right && top <= y0 && y1 <= bottom {
                continue; // no pixel of this tile is outside the rectangle
            }
            charge_tile(budget, MASK_TILE)?;
            let tile = hide.tile_mut((tx, ty));
            for y in y0..y1 {
                let row = &mut tile[(y - y0) as usize * TILE..][..(x1 - x0) as usize];
                if (top..bottom).contains(&y) {
                    // left and right of the rectangle
                    let a = (left.clamp(x0, x1) - x0) as usize;
                    let b = (right.clamp(x0, x1) - x0) as usize;
                    row[..a].fill(outside);
                    row[b..].fill(outside);
                } else {
                    row.fill(outside);
                }
            }
        }
    }
    Ok(())
}

/// Skip white spans before accessing the map. A uniform white channel
/// must never materialize a tile or spend any of the decode budget.
fn mask_row(
    hide: &mut sumi_core::selection::Mask,
    left: i32,
    y: i32,
    width: usize,
    row: psd::SampleRow<'_>,
    budget: &mut usize,
) -> psd::Res<()> {
    if matches!(row, psd::SampleRow::Uniform(255)) {
        return Ok(());
    }
    for (kx, ox, xs) in spans(left, width) {
        if xs.clone().all(|i| row.at(i) == 255) {
            continue;
        }
        let key = (kx, y.div_euclid(TILE as i32));
        if !hide.tiles.contains_key(&key) {
            charge_tile(budget, MASK_TILE)?;
        }
        let start = y.rem_euclid(TILE as i32) as usize * TILE + ox;
        let dst = &mut hide.tile_mut(key)[start..][..xs.len()];
        for (d, i) in dst.iter_mut().zip(xs) {
            *d = 1.0 - f32::from(row.at(i)) / 255.0;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_core::BlendMode;

    #[test]
    fn sparse_folder_mask_and_independent_display_units_round_trip() {
        let mut doc = Document::new(2, 2, Some(Color::WHITE)).unwrap();
        let child = doc.layers.pop().unwrap();
        let mut folder = Layer::folder(doc.alloc_id(), "组", vec![child]);
        let mut mask = LayerMask::new();
        mask.hide_mut().set(-1, -1, 1.0);
        mask.hide_mut().set(2, 2, 1.0);
        folder.mask = Some(mask);
        doc.layers.push(folder);
        for (flags, units) in [([1, 0], [0, 1, 0, 1]), ([0, 1], [0, 2, 0, 2])] {
            doc.file_extra.flags = flags;
            for big in [false, true] {
                let (bytes, _) = psd_bytes(&doc, big).unwrap();
                let pos = bytes.windows(6).position(|v| v == b"8BIM\x03\xed").unwrap();
                for offset in [16, 24] {
                    assert_eq!(bytes[pos + offset..pos + offset + 4], units);
                }
                let back = load_sparse(&mut Cursor::new(bytes)).unwrap().doc;
                assert_eq!(back.file_extra.flags, flags);
                let mask = back.layers[0].mask.as_ref().unwrap();
                assert_eq!(mask.value(-1, -1), 1.0);
                assert_eq!(mask.value(2, 2), 1.0);
                assert_eq!(mask.value(0, 0), 0.0);
            }
        }
    }

    fn sparse_psb_round_trip(side: u32) -> u64 {
        let edge = side as i32 - 1;
        let paper = Color([18, 67, 114]);
        let mut doc = Document::new(side, side, Some(paper)).unwrap();
        let layer = &mut doc.layers[0];
        layer.set_pixel(0, 0, [1.0, 0.0, 0.0, 1.0]);
        layer.set_pixel(edge, edge, [0.0, 0.0, 1.0, 1.0]);
        let mut mask = LayerMask::default();
        mask.hide_mut().set(2, 2, 0.5);
        mask.hide_mut().set(edge - 2, edge - 2, 1.0);
        layer.mask = Some(mask);

        let path = std::env::temp_dir().join(format!(
            "sumi-sparse-roundtrip-{side}-{}.psb",
            std::process::id()
        ));
        assert!(
            psd_bytes(&doc, false)
                .unwrap_err()
                .to_string()
                .contains("A PSD image can be at most 30000 pixels")
        );
        assert!(save_psd(&doc, &path, true).unwrap().is_empty());
        let size = std::fs::metadata(&path).unwrap().len();
        let back = load_psd(&path).unwrap().doc;
        std::fs::remove_file(path).unwrap();
        assert_eq!((back.width, back.height), (side, side));
        assert_eq!(back.background, Some(paper));
        assert_eq!(back.layers[0].tiles.len(), 2);
        assert_eq!(back.layers[0].pixel(0, 0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(back.layers[0].pixel(edge, edge), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(back.layers[0].pixel(edge / 2, edge / 2), [0.0; 4]);
        let mask = &back.layers[0].mask.as_ref().unwrap().hide;
        assert_eq!(mask.tiles.len(), 2);
        assert!((mask.get(2, 2) - 0.5).abs() < 1.0 / 255.0);
        assert_eq!(mask.get(edge - 2, edge - 2), 1.0);
        doc.width = 300_001;
        assert!(
            psd_bytes(&doc, true)
                .unwrap_err()
                .to_string()
                .contains("A PSB image can be at most 300000 pixels")
        );
        eprintln!("{side} × {side} PSB: {size} bytes");
        size
    }

    #[test]
    fn sparse_psb_file_round_trip_across_both_axes() {
        assert!(sparse_psb_round_trip(30_001) < 170_000_000);
    }

    #[test]
    #[ignore = "writes a 1.7 GB PSB temporary file"]
    fn maximum_square_psb_file_round_trip() {
        assert!(sparse_psb_round_trip(100_000) < 1_750_000_000);
    }

    #[test]
    fn packed_merged_planes_match_repeated_composites() {
        for paper in [None, Some(Color([13, 77, 111]))] {
            let mut doc = Document::new(517, 519, paper).unwrap();
            for x in 0..517 {
                let c = (x % 151) as f32 / 303.;
                doc.layers[0].set_pixel(x, 5, [c, 0.1, 0.4, 0.5]);
            }
            doc.layers[0].set_pixel(515, 518, [0., 0.5, 0., 1.]);
            for big in [false, true] {
                let mut expected = Cursor::new(Vec::new());
                let mut calls = 0;
                write_with_merged(&doc, big, &mut expected, |id, put| {
                    calls += 1;
                    for row in doc.render_rgba8().chunks_exact(doc.width as usize * 4) {
                        let plane: Vec<_> =
                            row.as_chunks::<4>().0.iter().map(|px| px[id]).collect();
                        put(psd::Row::Samples(&plane))?;
                    }
                    Ok(())
                })
                .unwrap();
                assert_eq!(calls, if paper.is_none() { 4 } else { 3 });
                for limit in [0, 2000, usize::MAX] {
                    let mut actual = Cursor::new(Vec::new());
                    let mut planes = merged::Merged::new(limit);
                    write_with_merged(&doc, big, &mut actual, |id, put| {
                        planes.plane(&doc, id, put)
                    })
                    .unwrap();
                    assert_eq!(planes.rendered, 4);
                    assert_eq!(actual, expected);
                }
            }
        }
    }

    #[test]
    fn merged_rle_matches_native_compositor_across_tile_boundaries() {
        for paper in [None, Some(Color([10, 20, 30]))] {
            let mut doc = Document::new(258, 259, paper).unwrap();
            let layer = &mut doc.layers[0];
            layer.set_pixel(1, 0, [0.5, 0.0, 0.0, 0.5]);
            layer.set_pixel(257, 258, [0.0, 0.5, 0.0, 0.5]);
            for i in 0..256 {
                let af = i as f32 / 255.0;
                layer.set_pixel(i, 1, [0.731 * af, (1.0 - af) * af, 0.01 * af, af]);
            }
            let mut mask = LayerMask::default();
            mask.hide_mut().set(257, 258, 0.5);
            layer.mask = Some(mask);
            for big in [false, true] {
                let (bytes, _) = psd_bytes(&doc, big).unwrap();
                assert_eq!(psd::decode(&bytes).unwrap().composite, doc.render_rgba8());
                let sparse = load_sparse(&mut Cursor::new(&bytes)).unwrap().doc;
                let dense = load_dense(&bytes).unwrap().doc;
                assert_eq!(sparse.background, dense.background);
                assert!(sparse.layers[0].tiles == dense.layers[0].tiles);
                assert_eq!(
                    sparse.layers[0].mask.as_ref().unwrap().hide,
                    dense.layers[0].mask.as_ref().unwrap().hide
                );
            }
        }
    }

    #[test]
    fn document_round_trips_through_psd_and_psb() {
        let mut doc = Document::new(300, 200, Some(Color::WHITE)).unwrap();
        let base = doc.layers[0].id;
        for y in 20..60 {
            for x in 250..290 {
                doc.layers[0].set_pixel(x, y, [0.5, 0.0, 0.0, 0.5]);
            }
        }
        let id = doc.alloc_id();
        let mut inner = Layer::new(id, "线稿");
        inner.props.blend = BlendMode::Multiply;
        inner.props.opacity = 128.0 / 255.0;
        inner.props.clipping = true;
        inner.set_pixel(5, 5, [0.0, 0.0, 1.0, 1.0]);
        let mut mask = LayerMask::default();
        mask.hide_mut().set(5, 6, 1.0);
        inner.mask = Some(mask);
        let fid = doc.alloc_id();
        let mut folder = Layer::folder(fid, "组", vec![inner]);
        folder.props.pass_through = true;
        doc.layers.push(folder);
        for big in [false, true] {
            let (bytes, notes) = psd_bytes(&doc, big).unwrap();
            assert!(notes.is_empty(), "{notes:?}");
            let back = load_psd_bytes(&bytes).unwrap().doc;
            assert_eq!(back.layers.len(), 2);
            let l0 = &back.layers[0];
            // PSD keeps 8 bits per channel
            let (a, b) = (l0.pixel(260, 30), doc.layer(base).unwrap().pixel(260, 30));
            assert!(
                a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1.0 / 255.0),
                "{a:?} {b:?}"
            );
            let f = &back.layers[1];
            assert!(f.props.pass_through);
            let c = &f.children.as_ref().unwrap()[0];
            assert_eq!(c.props.name, "线稿");
            assert_eq!(c.props.blend, BlendMode::Multiply);
            assert!(c.props.clipping);
            assert!((c.props.opacity - 128.0 / 255.0).abs() < 1e-6);
            assert_eq!(c.pixel(5, 5), [0.0, 0.0, 1.0, 1.0]);
            let m = c.mask.as_ref().unwrap();
            assert_eq!(m.hide.get(5, 6), 1.0);
            assert_eq!(m.hide.get(5, 5), 0.0);
        }
    }

    #[test]
    fn unreadable_vector_layers_are_reported_not_exported() {
        let mut doc = Document::new(10, 10, None).unwrap();
        doc.layers[0].foreign = Some(sumi_core::layer::Foreign {
            kind: sumi_core::layer::VectorKind::Linework,
            tag: *b"liwk",
            blocks: Vec::new(),
        });
        let (bytes, notes) = psd_bytes(&doc, false).unwrap();
        assert_eq!(notes.len(), 1);
        // Transparent paper: no paper layer, and white paper when opened.
        let back = load_psd_bytes(&bytes).unwrap().doc;
        assert_eq!(back.background, Some(Color::WHITE));
        assert_eq!(back.layers.len(), 1);
    }

    fn painted(id: u32, name: &str, rgb: [f32; 3]) -> Layer {
        let mut l = Layer::new(id, name);
        for y in 2..6 {
            for x in 3..9 {
                l.set_pixel(x, y, [rgb[0], rgb[1], rgb[2], 1.0]);
            }
        }
        l
    }

    #[test]
    fn sai_parity_folder_masks_fill_modes_vectors_effects_and_paper() {
        use std::sync::Arc;
        use sumi_core::layer::PaperTexture;
        use sumi_core::linework::{Linework, LineworkKind};
        use sumi_core::text::{TextLayer, TextRun};

        let mut doc = Document::new(40, 30, Some(Color([10, 20, 30]))).unwrap();
        doc.resolution = 3_000_000;
        doc.layers.clear();
        let mut layers = Vec::new();
        for (i, mode) in [
            BlendMode::Shade,
            BlendMode::Shine,
            BlendMode::ShadeShine,
            BlendMode::Burn,
            BlendMode::Dodge,
            BlendMode::BurnDodge,
            BlendMode::HardMix,
            BlendMode::Difference,
            BlendMode::TsHardMix,
            BlendMode::TsDifference,
            BlendMode::LinearBurn,
        ]
        .into_iter()
        .enumerate()
        {
            let mut l = painted(10 + i as u32, &format!("m{i}"), [0.2, 0.4, 0.6]);
            l.props.blend = mode;
            l.props.opacity = 100.0 / 255.0;
            layers.push(l);
        }
        // Pen and text layers export what their tiles hold.
        let mut pen = painted(30, "pen", [1.0, 0.0, 0.0]);
        pen.linework = Some(Arc::new(Linework {
            kind: LineworkKind::Ink,
            shapes: Vec::new(),
        }));
        let mut text = painted(31, "text", [0.0, 1.0, 0.0]);
        text.text = Some(Arc::new(TextLayer::new(
            [3.0, 2.0],
            TextRun {
                text: "A".into(),
                font: "Arial".into(),
                size: 10.0,
                color: Color([0, 255, 0]),
                bold: false,
                italic: false,
            },
        )));
        // Effects are dropped, the pixels are the layer's own.
        let mut fx = painted(32, "fx", [0.0, 0.0, 1.0]);
        fx.props.paper = Some(PaperTexture {
            name: "none".into(),
            strength: 80,
            scale: 100,
            flag: 0,
        });
        fx.props.locks.position = true;
        layers.extend([pen, text, fx]);
        let mut folder = Layer::folder(50, "组", layers);
        folder.props.clipping = true;
        folder.props.opacity = 200.0 / 255.0;
        folder.props.locks.all = true;
        let mut mask = LayerMask::default();
        mask.hide_mut().set(4, 3, 1.0);
        mask.flags[2] = 0;
        folder.mask = Some(mask);
        doc.layers.push(painted(2, "base", [1.0, 1.0, 0.0]));
        doc.layers.push(folder);

        for big in [false, true] {
            let (bytes, notes) = psd_bytes(&doc, big).unwrap();
            assert_eq!(notes.len(), 3, "{notes:?}");
            assert!(notes[2].to_string().contains("paper texture"), "{notes:?}");
            let back = load_psd_bytes(&bytes).unwrap().doc;
            assert_eq!(back.background, Some(Color([10, 20, 30])));
            assert_eq!(back.resolution, 3_000_000);
            assert_eq!(back.layers.len(), 2);
            let f = &back.layers[1];
            assert!(f.props.clipping && f.props.locks.all);
            assert!((f.props.opacity - 200.0 / 255.0).abs() < 1e-6);
            let m = f.mask.as_ref().expect("folder mask");
            assert_eq!((m.hide.get(4, 3), m.hide.get(5, 3)), (1.0, 0.0));
            assert_eq!(m.flags[2], 0);
            let kids = f.children.as_ref().unwrap();
            let want = doc.layers[1].children.as_ref().unwrap();
            assert_eq!(kids.len(), want.len());
            for (k, w) in kids.iter().zip(want) {
                assert_eq!(k.props.name, w.props.name);
                assert_eq!(k.props.blend, w.props.blend, "{}", w.props.name);
                assert!((k.props.opacity - w.props.opacity).abs() < 1e-6);
                assert_eq!(k.props.locks, w.props.locks);
                assert!(k.linework.is_none() && k.text.is_none() && k.props.paper.is_none());
                let (a, b) = (k.pixel(4, 3), w.pixel(4, 3));
                assert!(
                    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1.0 / 255.0),
                    "{} {a:?} {b:?}",
                    w.props.name
                );
                assert_eq!(k.pixel(9, 3), [0.0; 4]);
            }
        }
    }
    /// FF-07: the decoder's budget counts rectangles; tiles and the hidden
    /// surroundings of a mask came on top without any limit, so 60 records
    /// (15 KB) made 240 MiB of mask and each further record 4 MiB more.
    #[test]
    fn imported_tiles_match_setting_straight_pixels() {
        let (width, height) = (513u32, 263u32);
        let mut reference = Layer::new(1, "pixels");
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let a = if x < 13 { 0 } else { (1 + (x + y) % 255) as u8 };
                let (r, g, b) = (x as u8, y as u8, (x ^ y) as u8);
                rgba.extend([r, g, b, a]);
                if a != 0 {
                    let alpha = f32::from(a) / 255.;
                    let c = |v| f32::from(v) / 255. * alpha;
                    reference.set_pixel(x as i32 - 13, y as i32 - 1, [c(r), c(g), c(b), alpha]);
                }
            }
        }
        let layer = PsdLayer {
            width,
            height,
            rgba,
            left: -13,
            top: -1,
            name: "pixels".into(),
            opacity: 255,
            blend: BlendMode::Normal,
            visible: true,
            clipping: false,
            locks: Default::default(),
            mask: None,
        };
        let mut budget = reference.tiles.len() * PAINT_TILE;
        assert_eq!(reference.tiles.len(), 6);
        assert!(import_pixels(&layer, &mut budget).unwrap() == reference.tiles);
        assert_eq!(budget, 0);
        assert!(import_pixels(&layer, &mut (6 * PAINT_TILE - 1)).is_err());
    }

    #[test]
    fn document_decode_validates_discarded_merged_image() {
        for big in [false, true] {
            let mut doc = Document::new(37, 31, None).unwrap();
            doc.layers[0].set_pixel(5, 2, [1., 0., 0., 1.]);
            let bytes = psd_bytes(&doc, big).unwrap().0;
            let mut expected = psd::decode(&bytes).unwrap();
            assert_eq!(expected.composite.len(), 37 * 31 * 4);
            expected.composite.clear();
            assert_eq!(expected, psd::decode_for_document(&bytes).unwrap());
            let short = &bytes[..bytes.len() - 1];
            assert_eq!(
                psd::decode(short).unwrap_err().to_string(),
                psd::decode_for_document(short).unwrap_err().to_string()
            );
        }
    }

    #[test]
    fn tiles_of_an_imported_psd_are_budgeted() {
        use crate::fault::docs::{PsdFile, PsdRecord};
        let file = |record: fn() -> PsdRecord, count: usize| {
            PsdFile {
                size: (1000, 1000),
                depth: 8,
                gray: false,
                compression: 1,
                records: (0..count).map(|_| record()).collect(),
            }
            .bytes()
        };
        // Hides the whole canvas: 4 x 4 tiles of 256 KiB each.
        let hidden = || PsdRecord {
            mask: Some(([0; 4], 0)),
            ..PsdRecord::layer([0; 4])
        };
        // One pixel wide, 1000 high: 4 tiles of 512 KiB for 1000 pixels.
        let thin = || PsdRecord::layer([0, 7, 1000, 8]);
        for (record, tiles) in [
            (hidden as fn() -> PsdRecord, 16 * MASK_TILE),
            (thin, 4 * PAINT_TILE),
        ] {
            let bytes = file(record, 3);
            let doc = load_dense_within(&bytes, 3 * tiles).unwrap().doc;
            assert_eq!(doc.layers.len(), 3);
            let err = load_dense_within(&bytes, 3 * tiles - 1).unwrap_err();
            assert!(err.to_string().contains("budget"), "{err}");
        }
    }

    /// The tile-wise fill against the obvious pixel-wise one.
    #[test]
    fn masks_hidden_outside_match_a_fill_by_pixel() {
        let (width, height) = (600, 300);
        for (left, top, w, h) in [
            (0, 0, 0, 0),
            (10, 20, 30, 40),
            (-50, -50, 100, 100),
            (256, 0, 256, 256),
            (0, 0, 600, 300),
            (-10, 250, 700, 10),
            (590, 290, 100, 100),
            (700, 400, 5, 5),
            (-20, 10, 5, 5),
        ] {
            for default in [0u8, 100, 255] {
                let data = (0..w * h).map(|i| (i * 7 % 256) as u8).collect();
                let mask = PsdMask {
                    left,
                    top,
                    width: w as u32,
                    height: h as u32,
                    data,
                    default,
                    enabled: true,
                    relative: false,
                };
                let got = import_mask(&mask, width, height, &mut (1 << 30)).unwrap();
                let mut want = sumi_core::selection::Mask::new();
                for y in 0..height as i32 {
                    for x in 0..width as i32 {
                        let inside = (left..left + w).contains(&x) && (top..top + h).contains(&y);
                        if !inside && default != 255 {
                            want.set(x, y, 1.0 - f32::from(default) / 255.0);
                        }
                    }
                }
                for (i, &v) in mask.data.iter().enumerate() {
                    if v != 255 {
                        let i = i as i32;
                        want.set(left + i % w, top + i / w, 1.0 - f32::from(v) / 255.0);
                    }
                }
                assert!(*got.hide == want, "{left},{top} {w}x{h}, default {default}");
            }
        }
    }
}
