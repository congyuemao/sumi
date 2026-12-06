//! Ver.1 canvas and layer streams. On disk, FourCC
//! tags are little-endian 32-bit words, so the "name" tag occupies the four
//! bytes "eman".

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sumi_core::document::MAX_DEPTH;
use sumi_core::linework::Linework;
use sumi_core::linework::model::{LineworkKind, MAX_PATH_NODES};
use sumi_core::linework::ver1::{Ver1Line, Ver1Node};
use sumi_core::{BlendMode, Color, Document, EffectColor, Fringe, Layer, LayerMask, PaperTexture};

use super::archive::Archive;
use super::pixels::{PixelBudget, read_mask, read_raster};
use super::{bad, legacy_name};
use crate::{Error, Loaded, Result};

fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (field, rest) = data
        .split_at_checked(n)
        .ok_or_else(|| bad("truncated field or chunk"))?;
    *data = rest;
    Ok(field)
}

fn word(data: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(take(data, 4)?.try_into().unwrap()))
}

fn exact(data: &[u8], len: usize) -> Result<&[u8]> {
    if data.len() != len {
        return Err(bad(format!(
            "expected {len} bytes in chunk, found {}",
            data.len()
        )));
    }
    Ok(data)
}

fn field_u32(data: &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(exact(data, 4)?.try_into().unwrap()))
}

/// Every stream ends its metadata with a zero tag and no length. Pixel data
/// starts immediately after that tag. Unknown chunk payloads are borrowed.
fn chunks(data: &mut &[u8], mut visit: impl FnMut([u8; 4], &[u8]) -> Result<()>) -> Result<()> {
    for _ in 0..4096 {
        let tag = word(data)?;
        if tag == 0 {
            return Ok(());
        }
        let n = word(data)? as usize;
        visit(tag.to_be_bytes(), take(data, n)?)?;
    }
    Err(bad("too many metadata chunks in one stream"))
}

#[derive(Default)]
struct Warnings(Vec<String>);

impl Warnings {
    fn add(&mut self, msg: String) {
        if self.0.len() < 128 {
            if !self.0.contains(&msg) {
                self.0.push(msg);
            }
        } else if self.0.len() == 128 {
            self.0.push("further SAI1 import warnings omitted".into());
        }
    }

    fn unknown(&mut self, owner: &str, tag: [u8; 4]) {
        self.add(format!("{owner}: skipped unknown chunk {}", tag_label(tag)));
    }
}

fn tag_label(tag: [u8; 4]) -> String {
    if tag.iter().all(|v| v.is_ascii_graphic() || *v == b' ') {
        format!("'{0}'", String::from_utf8_lossy(&tag))
    } else {
        format!("{:#010x}", u32::from_be_bytes(tag))
    }
}

struct Canvas {
    doc: Document,
    current: u32,
}

fn canvas(mut data: &[u8], notes: &mut Warnings) -> Result<Canvas> {
    let version = word(&mut data)?;
    if version != 0x10 {
        return Err(Error::Unsupported(format!(
            "unsupported SAI1 canvas version {version:#x}"
        )));
    }
    let width = word(&mut data)?;
    let height = word(&mut data)?;
    let mut doc = Document::new(width, height, Some(Color::WHITE))
        .map_err(|e| bad(format!("invalid SAI1 canvas dimensions: {e}")))?;
    doc.layers.clear();
    doc.effect_color = EffectColor::Ver1;
    // SAI1's resolution is dpi * 65536. The sumi/SAI2 document uses dpcm.
    let to_dpcm = |raw: u32| {
        (f64::from(raw) / 2.54)
            .round_ties_even()
            .clamp(1., 655_360_000.) as u32
    };
    doc.resolution = to_dpcm(72 << 16);
    let mut current = 0;
    chunks(&mut data, |tag, body| {
        match &tag {
            b"layr" => current = field_u32(body)?,
            b"reso" => {
                let body = exact(body, 8)?;
                doc.resolution = to_dpcm(field_u32(&body[..4])?);
                let unit = u16::from_le_bytes([body[4], body[5]]);
                let res_unit = u16::from_le_bytes([body[6], body[7]]);
                doc.file_extra.flags = [
                    if unit <= 3 { unit as u8 } else { 0 },
                    if res_unit <= 1 { res_unit as u8 } else { 0 },
                ];
            }
            b"wsrc" => {
                let id = field_u32(body)?;
                if id != 0 {
                    notes.add(format!(
                        "canvas: legacy wand source reference {id} was skipped"
                    ));
                }
            }
            _ => notes.unknown("canvas", tag),
        }
        Ok(())
    })?;
    if !data.is_empty() {
        notes.add(format!("canvas: skipped {} trailing bytes", data.len()));
    }
    Ok(Canvas { doc, current })
}

fn table(mut data: &[u8]) -> Result<Vec<u32>> {
    let count = word(&mut data)? as usize;
    if count > 512 {
        return Err(bad(format!("SAI1 layer table count {count} exceeds 512")));
    }
    Ok(take(&mut data, count * 8)?
        .as_chunks::<8>()
        .0
        .iter()
        .map(|entry| u32::from_le_bytes(entry[..4].try_into().unwrap()))
        .collect())
}

fn name(body: &[u8], id: u32, notes: &mut Warnings) -> String {
    let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
    let (text, lossy) = legacy_name(&body[..end]);
    if lossy {
        notes.add(format!("layer {id}: legacy text decoding used a fallback"));
    }
    text
}

/// Each line in a pen layer starts with its ID (0 ends the list), followed
/// by the node size, node count and a 26-byte style. Skip the tagged extras
/// before reading the nodes, as SAI 2 does. Return the lines and the number
/// of bytes left over.
fn read_linework(
    mut data: &[u8],
    layer_id: u32,
    notes: &mut Warnings,
) -> Result<(Vec<Ver1Line>, usize)> {
    let mut lines = Vec::new();
    loop {
        let line_id = word(&mut data)?;
        if line_id == 0 {
            return Ok((lines, data.len()));
        }
        let node_size = word(&mut data)? as usize;
        let count = word(&mut data)? as usize;
        // nodes are 15 or 16 bytes
        if !(15..=16).contains(&node_size) {
            return Err(bad(format!("pen line: unsupported node size {node_size}")));
        }
        let style = take(&mut data, 26)?;
        loop {
            let tag = word(&mut data)?;
            if tag == 0 {
                break;
            }
            let len = word(&mut data)? as usize;
            take(&mut data, len)?;
        }
        let bytes = count
            .checked_mul(node_size)
            .filter(|&n| n <= data.len())
            .ok_or_else(|| bad("pen line: truncated nodes"))?;
        let bytes = take(&mut data, bytes)?;
        if count > MAX_PATH_NODES {
            // Splitting restarts the brush coverage and changes the curve at the join.
            notes.add(format!("layer {layer_id}: skipped pen line {line_id} with {count} nodes (limit {MAX_PATH_NODES})"));
            continue;
        }
        let nodes = bytes
            .chunks_exact(node_size)
            .map(|n| {
                let i32_at = |i: usize| i32::from_le_bytes(n[i..i + 4].try_into().unwrap());
                Ver1Node {
                    x: i32_at(0),
                    y: i32_at(4),
                    pressure: i32_at(8),
                    corner: u16::from_le_bytes([n[12], n[13]]),
                }
            })
            .collect();
        let u32_at = |i: usize| u32::from_le_bytes(style[i..i + 4].try_into().unwrap());
        let u16_at = |i: usize| u16::from_le_bytes([style[i], style[i + 1]]);
        lines.push(Ver1Line {
            hardness: u32_at(0),
            width: u32_at(4) as i32,
            density: u32_at(8) as i32,
            color: [u16_at(18), u16_at(20), u16_at(22), u16_at(24)],
            pressure: style[17] != 0,
            nodes,
        });
    }
}

struct Record<'a> {
    kind: u32,
    rect: [i32; 4],
    folder: u32,
    owner: u32,
    mask_flags: u32,
    layer: Layer,
    tail: &'a [u8],
}

fn record<'a>(mut data: &'a [u8], notes: &mut Warnings) -> Result<Record<'a>> {
    let h = take(&mut data, 33)?;
    let i32_at = |i: usize| i32::from_le_bytes(h[i..i + 4].try_into().unwrap());
    let kind = i32_at(0) as u32;
    let id = i32_at(4) as u32;
    let origin = |i| {
        i32_at(i)
            .checked_sub(8)
            .ok_or_else(|| bad("layer origin overflows"))
    };
    let rect = [origin(8)?, origin(12)?, i32_at(16), i32_at(20)];
    if rect[2] < 0
        || rect[3] < 0
        || rect[0].checked_add(rect[2]).is_none()
        || rect[1].checked_add(rect[3]).is_none()
    {
        return Err(bad(format!("layer {id}: invalid pixel rectangle")));
    }
    let mut layer = if kind == 8 {
        Layer::folder(id, format!("Folder {id}"), Vec::new())
    } else {
        Layer::new(id, format!("Layer {id}"))
    };
    layer.props.opacity = f32::from(h[28].min(100)) / 100.;
    layer.props.visible = h[29] != 0;
    layer.props.locks.alpha = h[30] != 0;
    layer.props.clipping = h[31] != 0;
    let blend = word(&mut data)?.to_be_bytes();
    layer.props.pass_through = kind == 8 && blend == *b"pass";
    layer.props.blend = match &blend {
        b"norm" | b"pass" | b"cbin" => BlendMode::Normal,
        b"mul " => BlendMode::Multiply,
        b"scrn" => BlendMode::Screen,
        b"over" => BlendMode::Overlay,
        b"sub " => BlendMode::Shade,
        b"add " => BlendMode::Shine,
        b"adsb" => BlendMode::ShadeShine,
        _ => {
            notes.add(format!(
                "layer {id}: unknown blend {}, using Normal",
                tag_label(blend)
            ));
            BlendMode::Normal
        }
    };
    let mut folder = 0;
    let mut owner = 0;
    let mut mask_flags = 0;
    let (mut texture, mut scale, mut strength) = (String::new(), 100, 15);
    chunks(&mut data, |tag, body| {
        match &tag {
            b"name" => layer.props.name = name(exact(body, 256)?, id, notes),
            b"pfid" => folder = field_u32(body)?,
            b"plid" => owner = field_u32(body)?,
            b"fopn" => layer.props.open = exact(body, 1)?[0] != 0,
            b"vmrk" => layer.props.selection_source = exact(body, 1)?[0] != 0,
            b"lmfl" => mask_flags = field_u32(body)?,
            b"lorg" => {
                let b = exact(body, 8)?;
                if b != [8, 0, 0, 0, 8, 0, 0, 0] {
                    notes.add(format!("layer {id}: separate editing origin was skipped"));
                }
            }
            b"texn" => texture = name(exact(body, 64)?, id, notes),
            b"texp" => {
                let b = exact(body, 3)?;
                scale = u16::from_le_bytes([b[0], b[1]]);
                strength = u16::from(b[2]);
            }
            b"peff" => {
                let b = exact(body, 3)?;
                layer.props.fringe = (b[0] == 1).then(|| Fringe {
                    kind: "watr".into(),
                    width: u16::from(b[2]),
                    strength: u16::from(b[1]),
                });
            }
            _ => notes.unknown(&format!("layer {id}"), tag),
        }
        Ok(())
    })?;
    if !texture.is_empty() {
        layer.props.paper = Some(PaperTexture {
            name: texture,
            strength,
            scale,
            flag: 0,
        });
    }
    Ok(Record {
        kind,
        rect,
        folder,
        owner,
        mask_flags,
        layer,
        tail: data,
    })
}

struct Import {
    canvas: Canvas,
    notes: Warnings,
    pixels: PixelBudget,
    seen: HashSet<u32>,
    omitted: HashSet<u32>,
    mask_owners: HashMap<u32, u32>,
}

/// How far (in pixels) a layer rectangle may reach from the canvas centre.
const RECT_MARGIN: i32 = 100_000;
/// Layer rectangle bounds are rounded down to a multiple of this.
const RECT_ALIGN: i32 = 32;

/// Round down to a multiple of [`RECT_ALIGN`], toward negative infinity for
/// negative values too (-1 becomes -32).
fn align_down(v: i32) -> i32 {
    v.div_euclid(RECT_ALIGN) * RECT_ALIGN
}

impl Import {
    fn trailing(&mut self, id: u32, n: usize) {
        if n != 0 {
            self.notes
                .add(format!("layer {id}: skipped {n} trailing bytes"));
        }
    }

    fn insert(&mut self, data: &[u8]) -> Result<()> {
        let rec = record(data, &mut self.notes)?;
        let mut layer = rec.layer;
        let id = layer.id;
        if !self.seen.insert(id) {
            return Err(bad(format!("duplicate SAI1 object id {id}")));
        }
        // A layer rectangle must lie within RECT_MARGIN pixels of the canvas
        // centre, each bound rounded down to a multiple of RECT_ALIGN. Half
        // the canvas width sets the lower bound on both axes, which matches
        // the Ver.1 files SAI 2 accepts.
        let [x, y, w, h] = rec.rect;
        let half_width = self.canvas.doc.width as i32 / 2;
        let half_height = self.canvas.doc.height as i32 / 2;
        let min = align_down(half_width - RECT_MARGIN);
        let max_x = align_down(half_width + RECT_MARGIN);
        let max_y = align_down(half_height + RECT_MARGIN);
        if x < min || y < min || x + w > max_x || y + h > max_y {
            return Err(bad(format!(
                "layer {id}: pixel rectangle exceeds SAI1 coordinate limits"
            )));
        }
        if rec.owner != 0 {
            if !self.seen.contains(&rec.owner) || rec.owner == id {
                return Err(bad(format!(
                    "layer {id}: missing parent layer {}",
                    rec.owner
                )));
            }
            if rec.kind == 6
                && !self.omitted.contains(&rec.owner)
                && !self.mask_owners.contains_key(&rec.owner)
            {
                let canvas_size = [self.canvas.doc.width, self.canvas.doc.height];
                let parent = self
                    .canvas
                    .doc
                    .layer_mut(rec.owner)
                    .map_err(|_| bad("missing mask owner"))?;
                if parent.mask.is_some() {
                    return Err(bad(format!("layer {}: duplicate mask", rec.owner)));
                }
                let mut mask = LayerMask {
                    enabled: rec.mask_flags & 2 != 0,
                    flags: [
                        // Sumi stores hide, while SAI1 stores reveal. Flag 1
                        // selects Q14 inversion in SAI2's mask fetch callback.
                        1,
                        ((rec.mask_flags >> 1) & 1) as u8,
                        (rec.mask_flags & 1) as u8,
                        0,
                    ],
                    ..LayerMask::default()
                };
                let trailing = read_mask(
                    rec.tail,
                    rec.rect,
                    canvas_size,
                    mask.hide_mut(),
                    &mut self.pixels,
                )?;
                parent.mask = Some(mask);
                self.mask_owners.insert(id, rec.owner);
                self.trailing(id, trailing);
                return Ok(());
            }
            self.notes.add(format!(
                "skipped attached layer {id} (type {}, owner {})",
                rec.kind, rec.owner
            ));
            self.omitted.insert(id);
            return Ok(());
        }
        let trailing = match rec.kind {
            3 => read_raster(rec.tail, rec.rect, &mut layer, &mut self.pixels)?,
            8 => rec.tail.len(),
            // SAI 2 turns a Ver.1 pen layer into a pen layer of its own
            5 => {
                let (lines, trailing) = read_linework(rec.tail, id, &mut self.notes)?;
                let mut linework = Linework::new(LineworkKind::Ink);
                for line in &lines {
                    linework.push_ver1(line);
                }
                let size = (self.canvas.doc.width, self.canvas.doc.height);
                let tiles = linework
                    .render_with_tile_limit(
                        size,
                        None,
                        layer.props.paper.as_ref(),
                        self.pixels.remaining_pixel_tiles(),
                    )
                    .ok_or_else(PixelBudget::tile_limit_error)?;
                self.pixels
                    .charge_tiles::<sumi_core::tile::Px16>(tiles.len())?;
                layer.tiles = tiles;
                layer.linework = Some(Arc::new(linework));
                trailing
            }
            _ => {
                self.notes.add(format!(
                    "skipped SAI1 layer {id} ({:?}, type {})",
                    layer.props.name, rec.kind
                ));
                self.omitted.insert(id);
                return Ok(());
            }
        };
        self.trailing(id, trailing);
        // Native insertion prepends at the head, or immediately after the
        // parent folder in the top-down list. In sumi both cases are a push
        // at the top of the corresponding bottom-up sibling vector.
        let doc = &mut self.canvas.doc;
        if rec.folder == 0 {
            doc.layers.push(layer);
        } else {
            let parent = doc
                .location(rec.folder)
                .map_err(|_| bad(format!("layer {id}: missing folder {}", rec.folder)))?;
            if parent.depth >= MAX_DEPTH {
                return Err(bad(format!("layer {id}: folder depth exceeds {MAX_DEPTH}")));
            }
            doc.layer_mut(rec.folder)
                .map_err(|_| bad("missing parent folder"))?
                .children
                .as_mut()
                .ok_or_else(|| bad(format!("layer {id}: parent {} is not a folder", rec.folder)))?
                .push(layer);
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Loaded> {
        let doc = &mut self.canvas.doc;
        if doc.layers.is_empty() {
            if self.omitted.is_empty() {
                return Err(bad("SAI1 canvas has no layers"));
            }
            return Err(Error::Unsupported(format!(
                "SAI1 canvas has no importable layers: {}",
                self.notes.0.join("; ")
            )));
        }
        let raw: Vec<_> = doc.walk().iter().map(|l| l.id).collect();
        let new_ids = crate::ids::layer_ids(&raw, self.mask_owners.keys().copied());
        let max_id = new_ids.iter().copied().max().unwrap_or(1);
        let map: HashMap<_, _> = raw.into_iter().zip(new_ids).collect();
        let current = self
            .mask_owners
            .get(&self.canvas.current)
            .copied()
            .unwrap_or(self.canvas.current);
        doc.file_extra.current_layer = map
            .get(&current)
            .copied()
            .unwrap_or_else(|| map[&doc.layers.last().unwrap().id]);
        doc.for_each_layer_mut(|layer| {
            let new = map[&layer.id];
            if new != layer.id {
                self.notes
                    .add(format!("SAI1 layer id {} remapped to {new}", layer.id));
                layer.id = new;
            }
        });
        doc.set_next_id(max_id + 1);
        if doc.raster_count() == 0 {
            let id = doc.alloc_id();
            doc.layers.push(Layer::new(id, sumi_core::names::layer(1)));
            self.notes
                .add("SAI1 canvas has no paintable layer; added an empty layer".into());
        }
        Ok(Loaded {
            doc: self.canvas.doc,
            warnings: self
                .notes
                .0
                .into_iter()
                .map(sumi_core::Notice::Text)
                .collect(),
        })
    }
}

fn at_path(path: &str, error: Error) -> Error {
    match error {
        Error::MalformedSai1(msg) => bad(format!("{path}: {msg}")),
        Error::Unsupported(msg) => Error::Unsupported(format!("{path}: {msg}")),
        other => other,
    }
}

pub(super) fn load(archive: &mut Archive<'_>) -> Result<Loaded> {
    let mut notes = Warnings::default();
    let canvas = canvas(
        &archive
            .read("/canvas")?
            .ok_or_else(|| bad("missing /canvas"))?,
        &mut notes,
    )
    .map_err(|e| at_path("/canvas", e))?;
    let mut import = Import {
        canvas,
        notes,
        pixels: PixelBudget::default(),
        seen: HashSet::new(),
        omitted: HashSet::new(),
        mask_owners: HashMap::new(),
    };
    for (table_path, dir) in [("/laytbl", "/layers"), ("/subtbl", "/sublayers")] {
        let Some(raw) = archive.read(table_path)? else {
            if table_path == "/laytbl" {
                return Err(bad("missing /laytbl"));
            }
            continue;
        };
        let ids = table(&raw).map_err(|e| at_path(table_path, e))?;
        let consumed = 4 + ids.len() * 8;
        if raw.len() > consumed {
            import.notes.add(format!(
                "{table_path}: skipped {} trailing bytes",
                raw.len() - consumed
            ));
        }
        for id in ids {
            let path = format!("{dir}/{id:08x}");
            let data = archive
                .read(&path)?
                .ok_or_else(|| bad(format!("missing {path}")))?;
            let record_id = data
                .get(4..8)
                .ok_or_else(|| bad(format!("{path}: truncated layer header")))?;
            if record_id != id.to_le_bytes() {
                return Err(bad(format!(
                    "{path}: layer header id differs from its table entry"
                )));
            }
            import.insert(&data).map_err(|e| at_path(&path, e))?;
        }
    }
    import.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_bounds_round_down_to_multiples_of_32() {
        for (v, down) in [
            (0, 0),
            (31, 0),
            (32, 32),
            (-1, -32),
            (-32, -32),
            (-33, -64),
            (-99_969, -100_000),
            (100_031, 100_000),
        ] {
            assert_eq!(align_down(v), down, "{v}");
        }
        // half canvas width 31 and 32: the lower bound on both axes
        assert_eq!(align_down(31 - RECT_MARGIN), -100_000);
        assert_eq!(align_down(32 - RECT_MARGIN), -99_968);
        assert_eq!(align_down(32 + RECT_MARGIN), 100_032);
    }

    // Literal file byte order, independent of the production tag reader.
    fn field(out: &mut Vec<u8>, stored: &[u8; 4], data: &[u8]) {
        out.extend(stored);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
    }

    fn layer(kind: u32, id: u32, blend: &[u8; 4], fields: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = vec![0; 33];
        body[..4].copy_from_slice(&kind.to_le_bytes());
        body[4..8].copy_from_slice(&id.to_le_bytes());
        body[8] = 8;
        body[12] = 8;
        body[28] = 100;
        body[29] = 1;
        body.extend(blend);
        for &(tag, value) in fields {
            field(&mut body, tag, value);
        }
        body.extend([0; 4]);
        body
    }

    fn start() -> Import {
        let mut stream = vec![];
        for value in [16u32, 80, 50] {
            stream.extend(value.to_le_bytes());
        }
        let mut reso = Vec::from((300u32 << 16).to_le_bytes());
        reso.extend([2, 0, 1, 0]);
        field(&mut stream, b"oser", &reso);
        field(&mut stream, b"ryal", &22u32.to_le_bytes());
        stream.extend([0; 4]);
        let mut notes = Warnings::default();
        Import {
            canvas: canvas(&stream, &mut notes).unwrap(),
            notes,
            pixels: PixelBudget::default(),
            seen: HashSet::new(),
            omitted: HashSet::new(),
            mask_owners: HashMap::new(),
        }
    }

    #[test]
    fn folders_order_mask_flags_and_legacy_properties() {
        let mut imp = start();
        imp.insert(&layer(3, 15, b"mron", &[])).unwrap();
        imp.insert(&layer(8, 16, b"ssap", &[(b"npof", &[0])]))
            .unwrap();
        let folder = 16u32.to_le_bytes();
        let owner = 17u32.to_le_bytes();
        let mut n = [0; 256];
        n[..5].copy_from_slice(b"Paint");
        let mut paint = layer(
            3,
            17,
            b" lum",
            &[(b"difp", &folder), (b"eman", &n), (b"krmv", &[1])],
        );
        paint[28..32].copy_from_slice(&[55, 0, 1, 1]);
        imp.insert(&paint).unwrap();
        imp.insert(&layer(3, 18, b"bsda", &[(b"difp", &folder)]))
            .unwrap();
        imp.insert(&layer(
            6,
            22,
            b"mron",
            &[(b"dilp", &owner), (b"lfml", &[2, 0, 0, 0])],
        ))
        .unwrap();
        let loaded = imp.finish().unwrap();
        assert!(loaded.warnings.is_empty());
        let doc = loaded.doc;
        assert_eq!(doc.resolution, 7_740_472);
        assert_eq!(doc.file_extra.flags, [2, 1]);
        assert_eq!(doc.file_extra.current_layer, 17);
        assert_eq!(doc.effect_color, EffectColor::Ver1);
        assert_eq!(
            doc.layers.iter().map(|l| l.id).collect::<Vec<_>>(),
            [15, 16]
        );
        let folder = &doc.layers[1];
        assert!(folder.props.pass_through && !folder.props.open);
        assert_eq!(folder.children()[1].props.blend, BlendMode::ShadeShine);
        let paint = &folder.children()[0];
        assert_eq!(paint.props.name, "Paint");
        assert_eq!(paint.props.blend, BlendMode::Multiply);
        assert_eq!(paint.props.opacity, 0.55);
        assert!(!paint.props.visible);
        assert!(paint.props.clipping && paint.props.locks.alpha && paint.props.selection_source);
        let mask = paint.mask.as_ref().unwrap();
        assert!(mask.enabled);
        assert_eq!(mask.flags, [1, 1, 0, 0]);
        assert_eq!(mask.value(48, 32), 1.);
    }

    #[test]
    fn unknowns_and_disabled_mask_remain_distinguishable() {
        let mut imp = start();
        imp.insert(&layer(3, 7, b"????", &[(b"tset", &[0xde, 0xad])]))
            .unwrap();
        let mut pen = layer(5, 12, b"mron", &[]);
        pen.extend(pen_line());
        pen.extend([0; 4]);
        imp.insert(&pen).unwrap();
        imp.insert(&layer(
            6,
            13,
            b"mron",
            &[(b"dilp", &[7, 0, 0, 0]), (b"lfml", &[1, 0, 0, 0])],
        ))
        .unwrap();
        let loaded = imp.finish().unwrap();
        let notes = loaded
            .warnings
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(notes.contains("test") && notes.contains("????") && !notes.contains("type 5"));
        assert_eq!(loaded.doc.layers.len(), 2);
        let pen = &loaded.doc.layers[1];
        let lines = pen.linework.as_ref().expect("a pen layer");
        assert_eq!(lines.path_count(), 1);
        assert!(!pen.tiles.is_empty(), "the line is drawn");
        let mask = loaded.doc.layers[0].mask.as_ref().unwrap();
        assert!(!mask.enabled);
        assert_eq!(mask.flags, [1, 0, 1, 0]);
    }

    /// One line as SAI Ver.1.0.2d stores it: ID, node size, two nodes, the
    /// style from a real sample, one tagged extra (skipped).
    fn pen_line() -> Vec<u8> {
        let mut out = Vec::new();
        for v in [1u32, 16, 2] {
            out.extend(v.to_le_bytes());
        }
        out.extend([
            3, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0x80, 0x75, 0x80, 0x18, 0x80,
            0x19, 0x80, 0xff,
        ]);
        field(&mut out, b"txet", &[1, 2, 3]);
        out.extend([0; 4]);
        for (x, y, pressure) in [(10i32, 10i32, 0xffffi32), (60, 40, 0xfff1)] {
            out.extend((x << 16).to_le_bytes());
            out.extend((y << 16).to_le_bytes());
            out.extend(pressure.to_le_bytes());
            out.extend([0, 0x80, 0, 0]);
        }
        out
    }

    #[test]
    fn pen_lines_and_their_limits() {
        let mut stream = pen_line();
        stream.extend([0; 4]);
        let read = |bytes: &[u8]| read_linework(bytes, 12, &mut Warnings::default());
        let (lines, trailing) = read(&stream).unwrap();
        assert_eq!(trailing, 0);
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!(
            (line.hardness, line.width, line.density),
            (3, 0x10000, 0x100)
        );
        assert_eq!(line.color, [0x7580, 0x1880, 0x1980, 0xff80]);
        assert!(line.pressure);
        assert_eq!(line.nodes[1].x, 60 << 16);
        assert_eq!(line.nodes[1].corner, 0x8000);
        // every cut-short stream is refused
        for end in 0..stream.len() {
            assert!(read(&stream[..end]).is_err(), "{end}");
        }
        // node records SAI 2 cannot read, and node counts past the data
        let mut wide = stream.clone();
        wide[4..8].copy_from_slice(&17u32.to_le_bytes());
        assert!(read(&wide).is_err());
        let mut many = stream.clone();
        many[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(&many).is_err());
        // an empty pen layer is just the end marker
        assert_eq!(read(&[0; 4]).unwrap().0.len(), 0);
    }

    #[test]
    fn rejects_short_fields_huge_lengths_and_invalid_geometry() {
        let complete = layer(3, 2, b"mron", &[(b"eman", &[0; 256])]);
        for end in 0..complete.len() {
            assert!(
                record(&complete[..end], &mut Warnings::default()).is_err(),
                "{end}"
            );
        }
        let mut huge = complete.clone();
        huge[41..45].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(record(&huge, &mut Warnings::default()).is_err());
        for (i, val) in [(8, i32::MIN), (20, -1), (8, i32::MAX)] {
            let mut invalid = complete.clone();
            invalid[i..i + 4].copy_from_slice(&val.to_le_bytes());
            assert!(start().insert(&invalid).is_err());
        }
        assert!(table(&513u32.to_le_bytes()).is_err());
        assert!(table(&512u32.to_le_bytes()).is_err());
        assert!(table(&u32::MAX.to_le_bytes()).is_err());
        assert!(canvas(&1u32.to_le_bytes(), &mut Warnings::default()).is_err());
    }

    #[test]
    fn rejects_missing_parents_and_excessive_depth() {
        let mut imp = start();
        assert!(
            imp.insert(&layer(3, 99, b"mron", &[(b"difp", &[20, 0, 0, 0])]))
                .is_err()
        );
        for depth in 0..=MAX_DEPTH + 1 {
            let id = depth as u32 + 2;
            let parent = if depth == 0 { 0u32 } else { id - 1 };
            let result = imp.insert(&layer(8, id, b"ssap", &[(b"difp", &parent.to_le_bytes())]));
            assert_eq!(result.is_ok(), depth <= MAX_DEPTH);
        }
    }

    #[test]
    fn reserved_ids_are_remapped_after_resolving_folder_and_mask_references() {
        let mut imp = start();
        imp.insert(&layer(8, 1, b"ssap", &[])).unwrap();
        imp.insert(&layer(3, 0, b"mron", &[(b"difp", &1u32.to_le_bytes())]))
            .unwrap();
        imp.insert(&layer(6, 22, b"mron", &[(b"dilp", &1u32.to_le_bytes())]))
            .unwrap();
        // A real id occurring later is reserved before allocating replacements.
        imp.insert(&layer(3, 2, b"mron", &[])).unwrap();
        let doc = imp.finish().unwrap().doc;
        let folder = &doc.layers[0];
        assert!(folder.id > 2 && folder.children()[0].id > 2);
        assert_ne!(folder.id, folder.children()[0].id);
        assert_eq!(doc.file_extra.current_layer, folder.id);
        assert!(!folder.mask.as_ref().unwrap().enabled);
        assert_eq!(doc.layers[1].id, 2);
    }

    #[test]
    fn pen_layers_share_the_document_tile_budget() {
        let mut imp = start();
        imp.pixels = PixelBudget::with_one_tile_left();
        let pen = |id| {
            let mut record = layer(5, id, b"mron", &[]);
            record.extend(pen_line());
            let mut overlap = pen_line();
            overlap[..4].copy_from_slice(&2u32.to_le_bytes());
            record.extend(overlap);
            record.extend([0; 4]);
            record
        };
        imp.insert(&pen(12)).unwrap();
        assert_eq!(imp.canvas.doc.layer(12).unwrap().tiles.len(), 1);
        assert!(
            matches!(imp.insert(&pen(13)), Err(Error::Unsupported(msg)) if msg.contains("512 MiB"))
        );
        assert!(imp.canvas.doc.layer(13).is_err());
        let mask = layer(6, 14, b"mron", &[(b"dilp", &12u32.to_le_bytes())]);
        assert!(
            matches!(imp.insert(&mask), Err(Error::Unsupported(msg)) if msg.contains("512 MiB"))
        );
    }

    #[test]
    fn one_pen_path_cannot_cross_into_an_unbudgeted_tile() {
        let mut imp = start();
        imp.canvas.doc.width = 512;
        imp.pixels = PixelBudget::with_one_tile_left();
        let mut stroke = pen_line();
        let last = stroke.len() - 16;
        stroke[last..last + 4].copy_from_slice(&(300i32 << 16).to_le_bytes());
        let mut record = layer(5, 12, b"mron", &[]);
        record.extend(stroke);
        record.extend([0; 4]);
        assert!(
            matches!(imp.insert(&record), Err(Error::Unsupported(msg)) if msg.contains("512 MiB"))
        );
        assert!(imp.canvas.doc.layer(12).is_err());
    }

    fn pen_line_with_count(count: u32) -> Vec<u8> {
        let mut line = pen_line();
        line.truncate(line.len() - 2 * 16);
        line[8..12].copy_from_slice(&count.to_le_bytes());
        for i in 0..count {
            line.extend(((18 << 16) + i).to_le_bytes());
            line.extend((18u32 << 16).to_le_bytes());
            line.extend(0xffffu32.to_le_bytes());
            line.extend([0, 0x80, 0, 0]);
        }
        line
    }

    #[test]
    fn ver1_pen_node_limit_is_inclusive() {
        let mut stream = pen_line_with_count(MAX_PATH_NODES as u32);
        stream.extend([0; 4]);
        let mut notes = Warnings::default();
        let (lines, trailing) = read_linework(&stream, 12, &mut notes).unwrap();
        assert_eq!(lines[0].nodes.len(), MAX_PATH_NODES);
        assert_eq!(trailing, 0);
        assert!(notes.0.is_empty());
    }

    #[test]
    fn oversized_only_pen_path_leaves_an_editable_empty_layer() {
        let count = MAX_PATH_NODES as u32 + 1;
        let mut record = layer(5, 12, b"mron", &[]);
        record.extend(pen_line_with_count(count));
        assert!(start().insert(&record[..record.len() - 1]).is_err());
        record.extend([0; 4]);
        let mut imp = start();
        imp.insert(&record).unwrap();
        let loaded = imp.finish().unwrap();
        assert!(loaded.warnings.iter().any(|w| {
            w.to_string()
                .contains(&format!("skipped pen line 1 with {count} nodes"))
        }));
        let imported = loaded.doc.layer(12).unwrap();
        assert!(imported.tiles.is_empty());
        assert_eq!(imported.linework.as_ref().unwrap().path_count(), 0);
        let reopened = crate::load_bytes(&crate::save_bytes(&loaded.doc).unwrap()).unwrap();
        assert_eq!(
            reopened
                .doc
                .layer(12)
                .unwrap()
                .linework
                .as_ref()
                .unwrap()
                .path_count(),
            0
        );
    }

    #[test]
    fn accepted_ver1_pen_layer_stays_editable_after_native_save() {
        for count in [2u32, 100_001] {
            let mut record = layer(5, 12, b"mron", &[]);
            record.extend(pen_line_with_count(count));
            if count > 2 {
                // A surviving line keeps this layer visible when the oversized line is skipped.
                let mut companion = pen_line();
                companion[..4].copy_from_slice(&2u32.to_le_bytes());
                record.extend(companion);
            }
            record.extend([0; 4]);
            let mut imp = start();
            if let Err(e) = imp.insert(&record) {
                assert!(count > 2, "short Ver.1 path rejected: {e}");
                continue;
            }
            let loaded = imp.finish().unwrap();
            if count > 2 {
                assert!(
                    loaded
                        .warnings
                        .iter()
                        .any(|w| w.to_string().contains("skipped pen line 1"))
                );
            }
            let doc = loaded.doc;
            assert_eq!(
                doc.layer(12).unwrap().linework.as_ref().unwrap().paths()[0]
                    .nodes
                    .len(),
                2
            );
            assert!(!doc.layer(12).unwrap().tiles.is_empty());
            let bytes = match crate::save_bytes(&doc) {
                Ok(bytes) => bytes,
                Err(e) if count > 2 => {
                    eprintln!("oversized path rejected before save: {e}");
                    continue;
                }
                Err(e) => panic!("short path could not be saved: {e}"),
            };
            let reopened = crate::load_bytes(&bytes).unwrap();
            assert_eq!(reopened.doc.render_rgba8(), doc.render_rgba8());
            assert!(
                reopened.doc.layer(12).unwrap().linework.is_some(),
                "saved {count} nodes, reopened without editable linework: {:?}",
                reopened.warnings
            );
        }
    }
}

/// Checks the pen layer import against a project saved by SAI Ver.1
/// (extracted files: `SUMI_SAI1_DUMP=<folder with canvas, laytbl, layers\>`).
/// Prints the lines; compare with the picture SAI showed.
#[cfg(test)]
#[test]
#[ignore = "needs an extracted SAI Ver.1 sample"]
fn real_ver1_pen_layer() {
    let dir = std::path::PathBuf::from(std::env::var_os("SUMI_SAI1_DUMP").unwrap());
    let mut notes = Warnings::default();
    let canvas = canvas(&std::fs::read(dir.join("canvas")).unwrap(), &mut notes).unwrap();
    let mut imp = Import {
        canvas,
        notes,
        pixels: PixelBudget::default(),
        seen: HashSet::new(),
        omitted: HashSet::new(),
        mask_owners: HashMap::new(),
    };
    for (tbl, folder) in [("laytbl", "layers"), ("subtbl", "sublayers")] {
        let Ok(bytes) = std::fs::read(dir.join(tbl)) else {
            continue;
        };
        for id in table(&bytes).unwrap() {
            imp.insert(&std::fs::read(dir.join(format!("{folder}/{id:08x}"))).unwrap())
                .unwrap();
        }
    }
    let loaded = imp.finish().unwrap();
    for w in &loaded.warnings {
        println!("note: {w}");
    }
    let mut pens = 0;
    for layer in loaded.doc.walk() {
        if let Some(lines) = &layer.linework {
            pens += 1;
            for p in lines.paths() {
                let first = &p.nodes[0];
                let last = p.nodes.last().unwrap();
                println!(
                    "{:?}: path {} size {:?} color {:?} {} nodes ({:.1},{:.1}) p{:.3} .. ({:.1},{:.1}) p{:.3}",
                    layer.props.name,
                    p.id,
                    p.size,
                    p.color,
                    p.nodes.len(),
                    first.x,
                    first.y,
                    first.pressure,
                    last.x,
                    last.y,
                    last.pressure
                );
            }
            println!("{} tiles drawn", layer.tiles.len());
        }
    }
    if let Some(out) = std::env::var_os("SUMI_SAI1_OUT") {
        let doc = &loaded.doc;
        let png = sumi_core::io::encode_png(&doc.render_rgba8(), doc.width, doc.height).unwrap();
        std::fs::write(out, png).unwrap();
    }
    assert!(pens > 0);
}
