use std::io::{Cursor, Seek, SeekFrom, Write};

use super::*;

pub(crate) fn packbits(row: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < row.len() {
        let mut run = 1;
        while i + run < row.len() && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 2 {
            out.push((1i32 - run as i32) as i8 as u8);
            out.push(row[i]);
            i += run;
            continue;
        }
        let start = i;
        while i < row.len() && i - start < 128 {
            if i + 1 < row.len()
                && row[i] == row[i + 1]
                && (i + 2 >= row.len() || row[i + 1] == row[i + 2])
            {
                break;
            }
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&row[start..i]);
    }
    out
}

fn pascal(name: &str) -> Vec<u8> {
    let bytes: Vec<u8> = name
        .chars()
        .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
        .take(255)
        .collect();
    let mut out = vec![bytes.len() as u8];
    out.extend(bytes);
    while out.len() % 4 != 0 {
        out.push(0);
    }
    out
}

pub(super) fn block(key: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = b"8BIM".to_vec();
    out.extend(key);
    let mut d = data.to_vec();
    if !d.len().is_multiple_of(2) {
        d.push(0);
    }
    out.extend((d.len() as u32).to_be_bytes());
    out.extend(d);
    out
}

pub(super) fn put_len(out: &mut Vec<u8>, n: usize, big: bool) -> Res<()> {
    if big {
        out.extend((n as u64).to_be_bytes());
    } else {
        out.extend(
            u32::try_from(n)
                .map_err(|_| bad("PSD section exceeds 4 GiB"))?
                .to_be_bytes(),
        );
    }
    Ok(())
}

fn check_pixels(data: &[u8], w: u32, h: u32, channels: usize) -> Res<()> {
    if data.len() != area(w as usize, h as usize, channels)? {
        return Err(bad("pixel buffer length does not match rectangle"));
    }
    Ok(())
}

/// Flags byte as SAI writes it: bit 3 always, bit 4 on folder and divider
/// records, bit 1 hidden, bit 0 transparency lock.
fn record_flags(folder: bool, visible: bool, locks: Locks) -> u8 {
    8 | if folder { 0x10 } else { 0 } | if visible { 0 } else { 2 } | u8::from(locks.alpha)
}
fn group_record(g: &PsdGroup, section: u32) -> Record {
    Record {
        rect: [0; 4],
        channels: [-1, 0, 1, 2].map(|id| (id, 0)).to_vec(),
        blend: g.blend,
        opacity: g.opacity,
        flags: record_flags(true, g.visible, g.locks),
        clipping: g.clipping,
        name: g.name.clone(),
        section,
        locks: lspf_bits(g.locks),
        mask: None,
    }
}
/// For opaque paper, SAI 2 adds a canvas-sized bottom record with three color
/// channels. It takes the localized name "背景" (Background) and locks both
/// transparency and position.
fn background_record(w: u32, h: u32, big: bool) -> Res<Record> {
    let channels = (0..3).map(|id| (id, 0)).collect();
    Ok(Record {
        rect: rect(0, 0, w, h, big)?,
        channels,
        blend: Some(BlendMode::Normal),
        opacity: 255,
        flags: 8,
        clipping: false,
        name: sumi_core::names::background(),
        section: 0,
        locks: 5,
        mask: None,
    })
}

impl Record {
    fn attach_mask(&mut self, m: &PsdMask, big: bool) -> Res<()> {
        let bounds = rect(m.left, m.top, m.width, m.height, big)?;

        if !matches!(m.default, 0 | 255) {
            return Err(bad("mask default must be 0 or 255"));
        }
        self.channels.push((-2, 0));
        let flags = u8::from(m.relative) | if m.enabled { 0 } else { 2 };
        self.mask = Some((bounds, m.default, flags));
        Ok(())
    }
}
/// An explicit work stack avoids recursion on caller-supplied group trees.
#[derive(Clone, Copy)]
enum Raster<'a> {
    Divider,
    Paper([u8; 3]),
    Node {
        index: usize,
        pixels: &'a [u8],
        mask: Option<&'a PsdMask>,
    },
}

fn records(nodes: &[PsdNode], big: bool) -> Res<Vec<(Record, Raster<'_>)>> {
    enum Work<'a> {
        Node(&'a PsdNode),
        End(&'a PsdGroup),
    }
    let mut work: Vec<_> = nodes.iter().rev().map(Work::Node).collect();
    let mut index = 0;
    let mut out = Vec::new();
    while let Some(item) = work.pop() {
        if out.len() >= i16::MAX as usize {
            return Err(bad("too many layer records"));
        }
        match item {
            Work::End(g) => {
                let mut folder = group_record(g, if g.open { 1 } else { 2 });
                if let Some(m) = &g.mask {
                    folder.attach_mask(m, big)?;
                }
                out.push((
                    folder,
                    Raster::Node {
                        index,
                        pixels: &[],
                        mask: g.mask.as_ref(),
                    },
                ));
                index += 1;
            }
            Work::Node(PsdNode::Group(g)) => {
                // SAI's divider: Normal, 255, flags 0x18, no locks or mask.
                let mut end = group_record(g, 3);
                end.blend = Some(BlendMode::Normal);
                end.opacity = 255;
                end.clipping = false;
                end.flags = 0x18;
                end.locks = 0;
                end.name = "</Layer group>".into();
                out.push((end, Raster::Divider));
                work.push(Work::End(g));
                work.extend(g.children.iter().rev().map(Work::Node));
            }
            Work::Node(PsdNode::Layer(l)) => {
                let rect = rect(l.left, l.top, l.width, l.height, big)?;
                let channels = [-1, 0, 1, 2].map(|id| (id, 0)).to_vec();
                let mut record = Record {
                    rect,
                    channels,
                    blend: Some(l.blend),
                    opacity: l.opacity,
                    flags: record_flags(false, l.visible, l.locks),
                    clipping: l.clipping,
                    name: l.name.clone(),
                    section: 0,
                    locks: lspf_bits(l.locks),
                    mask: None,
                };
                if let Some(m) = &l.mask {
                    record.attach_mask(m, big)?;
                }
                out.push((
                    record,
                    Raster::Node {
                        index,
                        pixels: &l.rgba,
                        mask: l.mask.as_ref(),
                    },
                ));
                index += 1;
            }
        }
    }
    Ok(out)
}
fn write_record(r: &Record, out: &mut Vec<u8>, big: bool) -> Res<()> {
    for v in r.rect {
        out.extend(v.to_be_bytes());
    }
    out.extend((r.channels.len() as u16).to_be_bytes());
    for (id, len) in &r.channels {
        out.extend(id.to_be_bytes());
        put_len(out, *len, big)?;
    }
    out.extend(b"8BIM");
    // Pass-through: SAI puts `norm` in the record and `pass` only in lsct.
    let key = r.blend.map_or(b"pass", psd_key);
    let fill = r.blend.is_some_and(|mode| FILL_MODES.contains(&mode));
    out.extend(r.blend.map_or(b"norm", psd_key));
    out.extend([
        if fill { 255 } else { r.opacity },
        u8::from(r.clipping),
        r.flags,
        0,
    ]);
    let mut extra = Vec::new();
    if let Some((rect, default, flags)) = r.mask {
        extra.extend(20u32.to_be_bytes());
        for v in rect {
            extra.extend(v.to_be_bytes());
        }
        extra.extend([default, flags, 0, 0]);
    } else {
        extra.extend(0u32.to_be_bytes());
    }
    extra.extend(0u32.to_be_bytes());
    extra.extend(pascal(&r.name));
    let units: Vec<_> = r.name.encode_utf16().collect();
    let mut luni = Vec::new();
    put_len(&mut luni, units.len(), false)?;
    for u in units {
        luni.extend(u.to_be_bytes());
    }
    extra.extend(block(b"luni", &luni));
    if r.section != 0 {
        let mut lsct = r.section.to_be_bytes().to_vec();
        if r.section != 3 {
            lsct.extend(b"8BIM");
            lsct.extend(key);
        }
        extra.extend(block(b"lsct", &lsct));
    }
    if r.locks != 0 {
        extra.extend(block(b"lspf", &r.locks.to_be_bytes()));
    }
    if fill {
        extra.extend(block(b"iOpa", &[r.opacity, 0, 0, 0]));
        extra.extend(block(b"tsly", &[0; 4]));
    }
    put_len(out, extra.len(), false)?;
    out.extend(extra);
    Ok(())
}

/// Write SAI 2's ResolutionInfo resource (0x03ED) in 16.16 pixels per inch,
/// with display units for resolution and size (PPI and cm by default).
fn resources(image: &PsdImage) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(res) = image.resolution {
        let ppi = (f64::from(res) * 2.54)
            .round()
            .clamp(0.0, f64::from(u32::MAX)) as u32;
        out.extend(b"8BIM");
        out.extend(0x3EDu16.to_be_bytes());
        out.extend([0, 0]);
        out.extend(16u32.to_be_bytes());
        for _ in 0..2 {
            out.extend(ppi.to_be_bytes());
            let [canvas, resolution] = image.display_units;
            out.extend((if resolution == 1 { 2u16 } else { 1 }).to_be_bytes());
            out.extend((if canvas == 1 { 1u16 } else { 2 }).to_be_bytes());
        }
    }
    out
}

/// Deferred merged planes have already been packed in the first plane's
/// pass. Keep the length checks and the row-count table common to both.
pub(crate) enum Row<'a> {
    Blank,
    Samples(&'a [u8]),
    Packed(&'a [u8]),
}

pub(crate) type PutRow<'a> = dyn FnMut(Row<'_>) -> Res<()> + 'a;

fn length(out: &mut impl Write, n: u64, big: bool) -> Res<()> {
    if big {
        out.write_all(&n.to_be_bytes())?;
    } else {
        out.write_all(
            &u32::try_from(n)
                .map_err(|_| bad("PSD section exceeds 4 GiB"))?
                .to_be_bytes(),
        )?;
    }
    Ok(())
}

/// The row-count table precedes the compressed bytes, including on the
/// merged image where a single table covers all planes. Fill it by seeking
/// back after writing the rows. Blank rows reuse a single PackBits packet.
fn write_rle<W: Write + Seek>(
    out: &mut W,
    big: bool,
    planes: &[Plane<'_>],
    mut rows: impl FnMut(&Plane<'_>, &mut PutRow<'_>) -> Res<()>,
) -> Res<()> {
    out.write_all(&1u16.to_be_bytes())?;
    let table = out.stream_position()?;
    let count: usize = planes
        .iter()
        .map(|p| (p.rect[2] - p.rect[0]) as usize)
        .sum();
    let table_bytes = count * if big { 4 } else { 2 };
    let mut counts = Vec::with_capacity(table_bytes);
    out.seek(SeekFrom::Current(table_bytes as i64))?;
    for plane in planes {
        let w = (plane.rect[3] - plane.rect[1]) as usize;
        let blank = packbits(&vec![plane.default; w]);
        rows(plane, &mut |row| {
            let packed;
            let data = match row {
                Row::Samples(row) => {
                    packed = packbits(row);
                    &packed
                }
                Row::Blank => &blank,
                Row::Packed(data) => data,
            };
            if big {
                counts.extend((data.len() as u32).to_be_bytes());
            } else {
                counts.extend(
                    u16::try_from(data.len())
                        .map_err(|_| bad("RLE row too large"))?
                        .to_be_bytes(),
                );
            }
            out.write_all(data)?;
            Ok(())
        })?;
    }
    let end = out.stream_position()?;
    out.seek(SeekFrom::Start(table))?;
    out.write_all(&counts)?;
    out.seek(SeekFrom::Start(end))?;
    Ok(())
}

/// Write RGB8 with row-wise PackBits. Record lengths are backpatched after
/// the last layer plane, so neither compressed planes nor the output file
/// have to be retained by the writer.
pub(crate) fn encode_to<W: Write + Seek>(
    image: &PsdImage,
    big: bool,
    out: &mut W,
    mut rows: impl FnMut(&Plane<'_>, &mut PutRow<'_>) -> Res<()>,
) -> Res<()> {
    dimensions(image.width, image.height, big, true)?;
    let mut recs = records(&image.layers, big)?;
    if let Some(rgb) = image.background {
        recs.insert(
            0,
            (
                background_record(image.width, image.height, big)?,
                Raster::Paper(rgb),
            ),
        );
    }
    let count = i16::try_from(recs.len()).map_err(|_| bad("too many layer records"))?;
    let channels = if image.background.is_some() { 3u16 } else { 4 };
    out.write_all(b"8BPS")?;
    out.write_all(&(if big { 2u16 } else { 1 }).to_be_bytes())?;
    out.write_all(&[0; 6])?;
    out.write_all(&channels.to_be_bytes())?;
    out.write_all(&image.height.to_be_bytes())?;
    out.write_all(&image.width.to_be_bytes())?;
    out.write_all(&[0, 8, 0, 3, 0, 0, 0, 0])?;
    let res = resources(image);
    length(out, res.len() as u64, false)?;
    out.write_all(&res)?;
    let lm = out.stream_position()?;
    length(out, 0, big)?;
    let info = out.stream_position()?;
    length(out, 0, big)?;
    let start = out.stream_position()?;
    out.write_all(&(if channels == 4 { -count } else { count }).to_be_bytes())?;
    let records_start = out.stream_position()?;
    let mut meta = Vec::new();
    for (rec, _) in &recs {
        write_record(rec, &mut meta, big)?;
    }
    out.write_all(&meta)?;
    for (rec, raster) in &mut recs {
        for (id, len) in &mut rec.channels {
            let before = out.stream_position()?;
            let (layer, data, bounds, default) = match *raster {
                Raster::Divider => (None, &[][..], rec.rect, 0),
                Raster::Paper(c) => (None, &[][..], rec.rect, c[*id as usize]),
                Raster::Node {
                    index,
                    pixels,
                    mask,
                } => {
                    if *id == -2 {
                        let mask = mask.ok_or_else(|| bad("missing mask"))?;
                        (
                            Some(index),
                            mask.data.as_slice(),
                            rec.mask.unwrap().0,
                            mask.default,
                        )
                    } else {
                        (Some(index), pixels, rec.rect, 0)
                    }
                }
            };
            if bounds == [0; 4] && rec.section != 0 && *id != -2 {
                out.write_all(&[0; 2])?;
            } else {
                let plane = Plane {
                    rect: bounds,
                    layer,
                    id: *id,
                    default,
                    data,
                };
                write_rle(out, big, &[plane], |p, put| {
                    if matches!(raster, Raster::Paper(_)) {
                        for _ in p.rect[0]..p.rect[2] {
                            put(Row::Blank)?;
                        }
                        Ok(())
                    } else {
                        rows(p, put)
                    }
                })?;
            }
            *len = usize::try_from(out.stream_position()? - before)
                .map_err(|_| bad("channel length overflow"))?;
        }
    }
    let bytes = out.stream_position()? - start;
    if bytes % 2 != 0 {
        out.write_all(&[0])?;
    }
    out.write_all(&0u32.to_be_bytes())?;
    let merged = out.stream_position()?;
    out.seek(SeekFrom::Start(lm))?;
    length(out, merged - info, big)?;
    length(out, bytes.next_multiple_of(2), big)?;
    out.seek(SeekFrom::Start(records_start))?;
    meta.clear();
    for (rec, _) in &recs {
        write_record(rec, &mut meta, big)?;
    }
    out.write_all(&meta)?;
    out.seek(SeekFrom::Start(merged))?;
    let planes: Vec<_> = (0..channels)
        .map(|id| Plane {
            rect: [0, 0, image.height as i32, image.width as i32],
            layer: None,
            id: id as i16,
            default: image.background.map_or(0, |c| c[id as usize]),
            data: &image.composite,
        })
        .collect();
    write_rle(out, big, &planes, rows)
}

/// Encode supplied straight-pixel buffers with the same streaming codec as
/// document export. This byte-returning API retains its encoded result.
pub fn encode(image: &PsdImage, big: bool) -> Result<Vec<u8>, PsdError> {
    let mut out = Cursor::new(Vec::new());
    encode_to(image, big, &mut out, |p, put| {
        let w = (p.rect[3] - p.rect[1]) as u32;
        let h = (p.rect[2] - p.rect[0]) as u32;
        let stride = if p.id == -2 { 1 } else { 4 };
        check_pixels(p.data, w, h, stride)?;
        let c = match p.id {
            -2 => 0,
            -1 => 3,
            c => c as usize,
        };
        for y in 0..h as usize {
            let row = &p.data[y * w as usize * stride..(y + 1) * w as usize * stride];
            let values: Vec<_> = row.chunks_exact(stride).map(|px| px[c]).collect();
            put(Row::Samples(&values))?;
        }
        Ok(())
    })?;
    Ok(out.into_inner())
}
