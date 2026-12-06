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

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sumi_core::layer::{LayerMask, LayerProps};
use sumi_core::notice::Lost;
use sumi_core::selection::to_rgba8;
use sumi_core::tile::{Tile, TileKey};
use sumi_core::{Color, Document, Layer, Notice, TILE};

use crate::psd::{self, PsdGroup, PsdImage, PsdLayer, PsdMask, PsdNode};
use crate::{Error, Loaded, Result};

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
    Composite { rgba: Vec<u8>, stride: usize },
    Paint(&'a Tile),
    Mask(&'a [f32]),
}

impl ChannelTile<'_> {
    fn sample(&self, x: usize, y: usize, c: usize) -> u8 {
        match self {
            Self::Composite { rgba, stride } => rgba[(y * stride + x) * 4 + c],
            Self::Paint(tile) => to_rgba8(tile.get(x, y))[c],
            Self::Mask(hide) => ((1.0 - hide[y * TILE + x].clamp(0.0, 1.0)) * 255.0).round() as u8,
        }
    }
}

fn write_document(doc: &Document, big: bool, out: &mut (impl Write + Seek)) -> Result<Vec<Notice>> {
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
        let source = plane.layer.map(|idx| sources[idx]);
        let keys: Vec<_> = match source {
            Some(l) if plane.id == -2 => l
                .mask
                .as_ref()
                .unwrap()
                .hide
                .tiles
                .keys()
                .copied()
                .collect(),
            Some(l) => l.tiles.keys().copied().collect(),
            None => sumi_core::io::content_keys_in_region(doc, [0, 0, doc.width, doc.height]),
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
                    let tile = match source {
                        None => ChannelTile::Composite {
                            rgba: doc.render_tile_rgba8(key, None),
                            stride: doc.tile_extent(key).0,
                        },
                        Some(l) if plane.id == -2 => {
                            ChannelTile::Mask(&l.mask.as_ref().unwrap().hide.tiles[&key])
                        }
                        Some(l) => ChannelTile::Paint(&l.tiles[&key]),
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
                    put(Some(row))?;
                }
            } else {
                for _ in 0..height {
                    put(None)?;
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
    input.read_exact(&mut header)?;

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
    let image = psd::decode(bytes).map_err(|e| Error::Malformed(e.to_string()))?;
    let paper = image.background.map_or(Color::WHITE, Color);
    let mut doc = Document::new(image.width, image.height, Some(paper))
        .map_err(|e| Error::Unsupported(e.to_string()))?;
    doc.file_extra.flags = image.display_units;
    if let Some(res) = image.resolution.filter(|&r| r > 0) {
        doc.resolution = res;
    }
    doc.layers.clear();
    let mut warnings = Vec::new();
    let layers = import(&image.layers, &mut doc, &mut warnings);
    doc.layers = layers;
    if doc.layers.is_empty() {
        let id = doc.alloc_id();
        doc.layers.push(Layer::new(id, sumi_core::names::layer(1)));
    }
    Ok(Loaded { doc, warnings })
}

fn malformed(e: psd::PsdError) -> Error {
    match e {
        psd::PsdError::Unsupported(s) => Error::Unsupported(s),
        psd::PsdError::Io(e) => Error::Io(e),
        e => Error::Malformed(e.to_string()),
    }
}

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
        let mut layer = match m.section {
            1 | 2 if stack.len() > 1 => Layer::folder(id, m.name.clone(), stack.pop().unwrap()),
            0 => Layer::new(id, m.name.clone()),
            _ => return Err(Error::Malformed("invalid group structure".into())),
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
            if m.rect[3] > m.rect[1] && (m.rect[0] < 0 || m.rect[1] < 0) {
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
        return Err(Error::Malformed("unclosed group".into()));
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
        if (cols as u64) * (rows as u64) * (TILE * TILE * 8) as u64 > *budget as u64 {
            return Err(psd::PsdError::Unsupported(
                "opaque paint exceeds import memory budget".into(),
            ));
        }
    }
    let mut alpha = |y: i32, row: psd::SampleRow<'_>| {
        if matches!(row, psd::SampleRow::Uniform(0)) {
            return Ok(());
        }
        for x in left..right {
            let a = row.at((x - left) as usize);
            if a == 0 {
                continue;
            }
            let key = sumi_core::tile::tile_key(x, y);
            let tile = match layer.tiles.entry(key) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    charge_tile(budget, TILE * TILE * 8)?;
                    e.insert(Tile::transparent())
                }
            };
            let idx =
                y.rem_euclid(TILE as i32) as usize * TILE + x.rem_euclid(TILE as i32) as usize;
            // Preserve the straight alpha byte until all color planes have
            // arrived; quantise once in the same float order as import_pixels.
            tile.raw_mut()[idx][3] = u16::from(a);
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
    let mut set = |x: i32, y: i32, v: u8| -> psd::Res<()> {
        if v != 255 {
            if !mask
                .hide
                .tiles
                .contains_key(&sumi_core::tile::tile_key(x, y))
            {
                charge_tile(budget, TILE * TILE * 4)?;
            }
            mask.hide_mut().set(x, y, 1.0 - f32::from(v) / 255.0);
        }
        Ok(())
    };
    let [top, left, bottom, right] = rect;
    if default != 255 {
        for y in 0..table.height as i32 {
            if (top..bottom).contains(&y) {
                for x in 0..left.clamp(0, table.width as i32) {
                    set(x, y, default)?;
                }
                for x in right.clamp(0, table.width as i32)..table.width as i32 {
                    set(x, y, default)?;
                }
            } else {
                for x in 0..table.width as i32 {
                    set(x, y, default)?;
                }
            }
        }
    }
    table.rows(input, plane, rect, |y, row| {
        if !matches!(row, psd::SampleRow::Uniform(255)) {
            for x in left..right {
                set(x, y, row.at((x - left) as usize))?;
            }
        }
        Ok(())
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

fn import(nodes: &[PsdNode], doc: &mut Document, warnings: &mut Vec<Notice>) -> Vec<Layer> {
    let mut out = Vec::new();
    for n in nodes {
        match n {
            PsdNode::Group(g) => {
                let children = import(&g.children, doc, warnings);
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
                    .map(|m| import_mask(m, doc.width, doc.height));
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
                l.tiles = import_pixels(p);
                if let Some(m) = &p.mask {
                    l.mask = Some(import_mask(m, doc.width, doc.height));
                }
                if p.width > 0 && (p.left < 0 || p.top < 0) {
                    warnings.push(Notice::PixelsOutsideKept {
                        layer: p.name.clone(),
                    });
                }
                out.push(l);
            }
        }
    }
    out
}

/// Straight RGBA8 at (left, top) as premultiplied tiles.
fn import_pixels(p: &PsdLayer) -> HashMap<TileKey, Tile> {
    let t = TILE as i32;
    let mut work: HashMap<TileKey, Vec<[f32; 4]>> = HashMap::new();
    for y in 0..p.height as i32 {
        for x in 0..p.width as i32 {
            let o = (y as usize * p.width as usize + x as usize) * 4;
            let a = p.rgba[o + 3];
            if a == 0 {
                continue;
            }
            let (cx, cy) = (p.left + x, p.top + y);
            let key = (cx.div_euclid(t), cy.div_euclid(t));
            let tile = work
                .entry(key)
                .or_insert_with(|| vec![[0.0; 4]; TILE * TILE]);
            let af = f32::from(a) / 255.0;
            let c = |v: u8| f32::from(v) / 255.0 * af;
            tile[cy.rem_euclid(t) as usize * TILE + cx.rem_euclid(t) as usize] =
                [c(p.rgba[o]), c(p.rgba[o + 1]), c(p.rgba[o + 2]), af];
        }
    }
    work.into_iter()
        .map(|(k, px)| (k, Tile::from_f32(&px)))
        .filter(|(_, tile)| !tile.is_empty())
        .collect()
}

/// A PSD mask (255 = visible) as a sumi mask over the canvas.
fn import_mask(m: &PsdMask, width: u32, height: u32) -> LayerMask {
    // SAI keeps the enabled switch and flag bit 0 in lmsk bytes 1 and 2.
    let mut mask = LayerMask {
        enabled: m.enabled,
        flags: [1, u8::from(m.enabled), u8::from(!m.relative), 0],
        ..LayerMask::default()
    };
    let outside = 1.0 - f32::from(m.default) / 255.0;
    let xs = m.left..m.left + m.width as i32;
    let ys = m.top..m.top + m.height as i32;
    if outside > 0.0 {
        for y in 0..height as i32 {
            for x in 0..width as i32 {
                if !ys.contains(&y) || !xs.contains(&x) {
                    mask.hide_mut().set(x, y, outside);
                }
            }
        }
    }
    for (row, y) in ys.enumerate() {
        for (col, x) in xs.clone().enumerate() {
            let value = m.data[row * m.width as usize + col];
            if value != 255 {
                mask.hide_mut().set(x, y, 1.0 - f32::from(value) / 255.0);
            }
        }
    }
    mask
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
}
