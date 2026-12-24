use std::io::{Read, Seek, SeekFrom};

use super::write::packbits;
use super::*;

/// Zero bytes that may follow the last channel inside the layer info. The
/// specification rounds its length up to 2, but files rounded up to 4 exist.
const MAX_LAYER_INFO_PADDING: u64 = 3;

/// Decoded pixel memory any PSD may ask for, plus [`DECODED_PER_FILE_BYTE`]
/// for each byte of the file. A small file cannot claim gigabytes of layers,
/// while a real large painting (whose channels take room in the file) can.
pub(super) const BASE_DECODED_BYTES: usize = 2 * 1024 * 1024 * 1024;
/// Above what RLE (64:1) or ZIP (about 1032:1, with the converted planes of
/// 16-bit data on top) can expand to.
const DECODED_PER_FILE_BYTE: usize = 4096;

pub(crate) fn decoded_budget(file_len: usize) -> usize {
    BASE_DECODED_BYTES.saturating_add(file_len.saturating_mul(DECODED_PER_FILE_BYTE))
}

pub(super) struct DecodeBudget(pub(super) usize);
impl DecodeBudget {
    fn for_file(len: usize) -> Self {
        Self(decoded_budget(len))
    }

    pub(super) fn charge(&mut self, bytes: usize) -> Res<()> {
        self.0 = self.0.checked_sub(bytes).ok_or_else(|| {
            bad("decoded pixel data exceeds this file's budget (2 GiB + 4096 × its size)")
        })?;
        Ok(())
    }
}

pub(super) fn unpackbits(data: &[u8], len: usize) -> Res<Vec<u8>> {
    let mut r = Reader { d: data };
    let mut out = Vec::new();
    while !r.d.is_empty() {
        let n = r.u8()? as i8;
        let count = if n >= 0 {
            n as usize + 1
        } else if n == -128 {
            0
        } else {
            (1 - n as i16) as usize
        };
        if count > len - out.len() {
            return Err(bad("PackBits row exceeds expected size"));
        }
        if n >= 0 {
            out.extend(r.take(count)?);
        } else if count > 0 {
            out.extend(std::iter::repeat_n(r.u8()?, count));
        }
    }
    if out.len() != len {
        return Err(bad("short PackBits row"));
    }
    Ok(out)
}

/// ZIP output is bounded before allocation; malformed streams cannot inflate indefinitely.
pub(super) fn unpack(
    comp: u16,
    body: &[u8],
    counts: &[usize],
    rows: usize,
    row_bytes: usize,
    depth: u16,
) -> Res<Vec<u8>> {
    let need = area(rows, row_bytes, 1)?;
    if need > body.len().saturating_mul(1100).saturating_add(65536) {
        return Err(bad("channel size inconsistent with compressed data"));
    }
    let mut out = match comp {
        0 => {
            if body.len() != need {
                return Err(bad("raw channel size mismatch"));
            }
            body.to_vec()
        }
        1 => {
            if counts.len() != rows {
                return Err(bad("RLE row count mismatch"));
            }
            let mut r = Reader { d: body };
            let mut out = Vec::new();
            for &n in counts {
                out.extend(unpackbits(r.take(n)?, row_bytes)?);
            }
            if !r.d.is_empty() {
                return Err(bad("extra RLE bytes"));
            }
            out
        }
        2 | 3 => {
            let mut z = flate2::bufread::ZlibDecoder::new(body);
            let mut out = Vec::new();
            (&mut z).take(need as u64 + 1).read_to_end(&mut out)?;
            if out.len() != need || z.total_in() != body.len() as u64 {
                return Err(bad("ZIP channel size mismatch"));
            }
            out
        }
        _ => return Err(PsdError::Unsupported(format!("compression {comp}"))),
    };
    if comp == 3 {
        for row in out.chunks_mut(row_bytes.max(1)) {
            if depth == 16 {
                let mut prev = 0u16;
                for c in row.as_chunks_mut::<2>().0 {
                    prev = prev.wrapping_add(u16::from_be_bytes([c[0], c[1]]));
                    c.copy_from_slice(&prev.to_be_bytes());
                }
            } else {
                for i in 1..row.len() {
                    row[i] = row[i].wrapping_add(row[i - 1]);
                }
            }
        }
    }
    Ok(out)
}
pub(super) fn samples(raw: &[u8], depth: u16) -> Vec<u8> {
    if depth == 8 {
        raw.to_vec()
    } else {
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|c| ((u32::from(u16::from_be_bytes([c[0], c[1]])) + 128) / 257) as u8)
            .collect()
    }
}
fn read_counts(r: &mut Reader<'_>, rows: usize, big: bool) -> Res<Vec<usize>> {
    let bytes = area(rows, if big { 4 } else { 2 }, 1)?;
    let mut table = Reader { d: r.take(bytes)? };
    (0..rows)
        .map(|_| {
            if big {
                table.len(false)
            } else {
                Ok(table.u16()? as usize)
            }
        })
        .collect()
}
pub(super) fn read_channel(data: &[u8], w: usize, h: usize, depth: u16, big: bool) -> Res<Vec<u8>> {
    let mut r = Reader { d: data };
    let comp = r.u16()?;
    let counts = if comp == 1 {
        read_counts(&mut r, h, big)?
    } else {
        Vec::new()
    };
    Ok(samples(
        &unpack(
            comp,
            r.d,
            &counts,
            h,
            area(w, depth as usize / 8, 1)?,
            depth,
        )?,
        depth,
    ))
}

/// A large document's channel range, kept on disk until needed.
#[derive(Clone, Copy)]
pub(crate) struct Channel {
    pub id: i16,
    start: u64,
    len: u64,
    /// A merged plane has its table in the shared composite header.
    merged: Option<(u16, u64)>,
}

impl Channel {
    pub(crate) fn is_merged(self) -> bool {
        self.merged.is_some()
    }
}

pub(crate) struct LayerEntry {
    pub meta: Record,
    pub planes: Vec<Channel>,
}

pub(crate) struct LayerTable {
    pub width: u32,
    pub height: u32,
    pub depth: u16,
    pub gray: bool,
    pub big: bool,
    pub resolution: Option<u32>,
    pub display_units: [u8; 2],
    pub entries: Vec<LayerEntry>,
}

fn field<const N: usize>(r: &mut impl Read) -> Res<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

fn end_of(r: &mut (impl Read + Seek), big: bool, limit: u64) -> Res<u64> {
    let len = if big {
        u64::from_be_bytes(field(r)?)
    } else {
        u64::from(u32::from_be_bytes(field(r)?))
    };
    r.stream_position()?
        .checked_add(len)
        .filter(|&p| p <= limit)
        .ok_or_else(|| bad("truncated section"))
}

/// 16-bit files commonly store their layers in the global Lr16 block. Prefer
/// the matching tagged table in the same order as the slice-based decoder.
fn select_layer_section(
    r: &mut (impl Read + Seek),
    big: bool,
    depth: u16,
    lm_end: u64,
) -> Res<u64> {
    let start = r.stream_position()?;
    if start == lm_end {
        return Ok(start);
    }
    let mut end = end_of(r, big, lm_end)?;
    let mut start = r.stream_position()?;
    r.seek(SeekFrom::Start(end))?;
    let global_mask_end = end_of(r, false, lm_end)?;
    r.seek(SeekFrom::Start(global_mask_end))?;
    while r.stream_position()? < lm_end {
        let first = field::<1>(r)?;
        if first == [0] {
            continue;
        }
        let rest = field::<3>(r)?;
        if first[0] != b'8' || (&rest != b"BIM" && &rest != b"B64") {
            return Err(bad("invalid global tagged block"));
        }
        let key = field::<4>(r)?;
        let block_end = end_of(r, big && BIG_KEYS.contains(&&key), lm_end)?;
        let block_start = r.stream_position()?;
        if (depth == 16 && &key == b"Lr16") || (depth == 8 && &key == b"Layr") {
            start = block_start;
            end = block_end;
        }
        r.seek(SeekFrom::Start(block_end + (block_end - block_start) % 2))?;
    }
    r.seek(SeekFrom::Start(start))?;
    Ok(end)
}

/// Index the selected layer table. Each channel must fit within the declared
/// layer section, independently of the bytes in the merged image.
pub(crate) fn layer_table(r: &mut (impl Read + Seek)) -> Res<LayerTable> {
    let end = r.seek(SeekFrom::End(0))?;
    r.seek(SeekFrom::Start(0))?;
    let hdr = field::<26>(r)?;
    let mut h = Reader { d: &hdr };
    if h.take(4)? != b"8BPS" {
        return Err(bad("wrong signature"));
    }
    let big = match h.u16()? {
        1 => false,
        2 => true,
        _ => return Err(bad("invalid version")),
    };
    h.take(6)?;
    let nc = h.u16()?;
    let height = h.u32()?;
    let width = h.u32()?;
    dimensions(width, height, big, true)?;
    let depth = h.u16()?;
    let mode = h.u16()?;
    if !matches!(depth, 8 | 16) || !matches!(mode, 1 | 3) || nc < mode || nc > 56 {
        return Err(bad("unsupported document header"));
    }
    let colors = end_of(r, false, end)?;
    r.seek(SeekFrom::Start(colors))?;
    let resources_end = end_of(r, false, end)?;
    let mut res = Resources::default();
    while r.stream_position()? < resources_end {
        if &field::<4>(r)? != b"8BIM" {
            break;
        }
        let id = u16::from_be_bytes(field(r)?);
        let n = field::<1>(r)?[0] as usize;
        r.seek(SeekFrom::Current((n + (n + 1) % 2) as i64))?;
        let end = end_of(r, false, resources_end)?;
        let n = end - r.stream_position()?;
        match id {
            0x03ED if n >= 16 => {
                res.read_resolution(field(r)?);
            }
            0x422 if n <= 65536 => {
                let mut data = vec![0; n as usize];
                r.read_exact(&mut data)?;
                res.sai1 = sai1_exif(&data) == Some(true);
            }
            _ => {}
        }
        r.seek(SeekFrom::Start(end + n % 2))?;
    }
    r.seek(SeekFrom::Start(resources_end))?;
    let lm_end = end_of(r, big, end)?;
    let layer_end = select_layer_section(r, big, depth, lm_end)?;
    let count = if r.stream_position()? == layer_end {
        0
    } else {
        i16::from_be_bytes(field(r)?).unsigned_abs()
    };
    let mut records = Vec::new();
    for _ in 0..count {
        let header = field::<18>(r)?;
        let channels = usize::from(u16::from_be_bytes([header[16], header[17]]));
        if channels > 56 {
            return Err(bad("too many layer channels"));
        }
        let fixed = channels * if big { 10 } else { 6 } + 16;
        let mut bytes = header.to_vec();
        bytes.resize(18 + fixed, 0);
        r.read_exact(&mut bytes[18..])?;
        let extra = u32::from_be_bytes(bytes[bytes.len() - 4..].try_into().unwrap()) as usize;
        if extra as u64 > layer_end.saturating_sub(r.stream_position()?) {
            return Err(bad("truncated record"));
        }
        let got = (&mut *r).take(extra as u64).read_to_end(&mut bytes)?;
        if got != extra {
            return Err(bad("truncated record"));
        }
        records.push(read_record(&mut Reader { d: &bytes }, big, res.sai1)?);
    }
    let mut start = r.stream_position()?;
    let mut entries = Vec::new();
    for rec in records {
        let mut planes = Vec::new();
        for (id, len) in rec.channels {
            planes.push(Channel {
                id,
                start,
                len: len as u64,
                merged: None,
            });
            start = start
                .checked_add(len as u64)
                .filter(|&n| n <= layer_end)
                .ok_or_else(|| bad("truncated layer channels"))?;
        }
        entries.push(LayerEntry {
            meta: rec.meta,
            planes,
        });
    }
    if start > layer_end || layer_end - start > MAX_LAYER_INFO_PADDING {
        return Err(bad("extra layer channel bytes"));
    }
    // For a layered image the merged preview can be skipped, as in SAI.
    // Verify its byte ranges too so a truncated large export is rejected.
    r.seek(SeekFrom::Start(lm_end))?;
    let comp = u16::from_be_bytes(field(r)?);
    if comp <= 1 {
        let tables = r.stream_position()?;
        let table_size = if comp == 1 {
            u64::from(height) * if big { 4 } else { 2 }
        } else {
            0
        };
        let mut start = tables + u64::from(nc) * table_size;
        let mut merged = Vec::new();
        for c in 0..nc {
            let mut len = 0;
            if comp == 1 {
                for _ in 0..height {
                    len += u64::from(row_count(r, big)?);
                }
            } else {
                len = u64::from(height) * u64::from(width) * u64::from(depth / 8);
            }
            let id = if c == mode { -1 } else { c as i16 };
            if c <= mode {
                merged.push(Channel {
                    id,
                    start,
                    len,
                    merged: Some((comp, tables + u64::from(c) * table_size)),
                });
            }
            start = start
                .checked_add(len)
                .filter(|&n| n <= end)
                .ok_or_else(|| bad("truncated composite"))?;
        }
        if start != end {
            return Err(bad("extra composite bytes"));
        }
        if entries.is_empty() {
            entries.push(LayerEntry {
                meta: Record {
                    rect: [0, 0, height as i32, width as i32],
                    channels: Vec::new(),
                    blend: Some(BlendMode::Normal),
                    opacity: 255,
                    flags: 8,
                    clipping: false,
                    name: "Background".into(),
                    section: 0,
                    locks: 0,
                    mask: None,
                },
                planes: merged,
            });
        }
    } else if entries.is_empty() || !matches!(comp, 2 | 3) {
        return Err(PsdError::Unsupported(format!(
            "large composite compression {comp}"
        )));
    }
    Ok(LayerTable {
        width,
        height,
        depth,
        gray: mode == 1,
        big,
        resolution: res.resolution,
        display_units: res.display_units,
        entries,
    })
}

fn row_count(r: &mut impl Read, big: bool) -> Res<u32> {
    Ok(if big {
        u32::from_be_bytes(field(r)?)
    } else {
        u32::from(u16::from_be_bytes(field(r)?))
    })
}

pub(crate) enum SampleRow<'a> {
    Uniform(u8),
    Values(&'a [u8]),
}

impl SampleRow<'_> {
    pub(crate) fn at(&self, x: usize) -> u8 {
        match self {
            Self::Uniform(v) => *v,
            Self::Values(row) => row[x],
        }
    }
}

impl LayerTable {
    /// Recognise canonical uniform PackBits rows without expanding blank
    /// pixels; for other rows at most one row of samples is materialised.
    pub(crate) fn rows(
        &self,
        r: &mut (impl Read + Seek),
        plane: Channel,
        rect: [i32; 4],
        mut consume: impl FnMut(i32, SampleRow<'_>) -> Res<()>,
    ) -> Res<()> {
        let (comp, data_at, data_len) = if let Some((comp, table)) = plane.merged {
            r.seek(SeekFrom::Start(table))?;
            (comp, Some(plane.start), plane.len)
        } else {
            r.seek(SeekFrom::Start(plane.start))?;
            if plane.len < 2 {
                return Err(bad("truncated channel"));
            }
            (u16::from_be_bytes(field(r)?), None, plane.len - 2)
        };
        let (w, h) = rect_size(rect, self.big)?;
        let row_bytes = w * usize::from(self.depth / 8);
        let counts: Vec<u32> = match comp {
            0 => Vec::new(),
            1 => (0..h).map(|_| row_count(r, self.big)).collect::<Res<_>>()?,
            _ => {
                return Err(PsdError::Unsupported(format!(
                    "large layer compression {comp}"
                )));
            }
        };
        let data_len = if let Some(pos) = data_at {
            r.seek(SeekFrom::Start(pos))?;
            data_len
        } else {
            data_len
                .checked_sub((counts.len() * if self.big { 4 } else { 2 }) as u64)
                .ok_or_else(|| bad("truncated channel table"))?
        };
        let mut r = r.take(data_len);
        let mut buf = Vec::new();
        let mut blank = Vec::new();
        let mut blank_value = None;
        for y in 0..h {
            let len = counts.get(y).map_or(row_bytes, |&n| n as usize);
            if len as u64 > r.limit() || len > 2 * row_bytes + 65_536 {
                return Err(bad("invalid channel row length"));
            }
            buf.resize(len, 0);
            r.read_exact(&mut buf)?;
            let cy = rect[0] + y as i32;
            if comp == 1
                && self.depth == 8
                && buf.len() == 2 * w.div_ceil(128)
                && let Some(&v) = buf.get(1)
            {
                if blank_value != Some(v) {
                    blank = packbits(&vec![v; w]);
                    blank_value = Some(v);
                }
                if buf == blank {
                    consume(cy, SampleRow::Uniform(v))?;
                    continue;
                }
            }
            let unpacked;
            let raw = if comp == 1 {
                unpacked = unpackbits(&buf, row_bytes)?;
                &unpacked
            } else {
                &buf
            };
            let converted;
            let row = if self.depth == 16 {
                converted = samples(raw, self.depth);
                &converted
            } else {
                raw
            };
            let first = row.first().copied().unwrap_or(0);
            consume(
                cy,
                if row.iter().all(|&v| v == first) {
                    SampleRow::Uniform(first)
                } else {
                    SampleRow::Values(row)
                },
            )?;
        }
        if r.limit() != 0 {
            return Err(bad("extra channel data"));
        }
        Ok(())
    }
}

struct ReadRecord {
    meta: Record,
    channels: Vec<(i16, usize)>,
}
pub(super) fn legacy_name(bytes: &[u8]) -> String {
    const CP1252: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    bytes
        .iter()
        .map(|&b| {
            if (0x80..0xa0).contains(&b) {
                CP1252[(b - 0x80) as usize]
            } else {
                char::from(b)
            }
        })
        .collect()
}
fn tagged<'a>(r: &mut Reader<'a>, big: bool) -> Res<([u8; 4], &'a [u8])> {
    let sig = r.take(4)?;
    if sig != b"8BIM" && sig != b"8B64" {
        return Err(bad("invalid tagged block signature"));
    }
    let key = r.array()?;
    let n = r.len(big && BIG_KEYS.contains(&&key))?;
    let data = r.take(n)?;
    if !n.is_multiple_of(2) {
        r.take(1)?;
    }
    Ok((key, data))
}
fn read_record(r: &mut Reader<'_>, big: bool, sai1: bool) -> Res<ReadRecord> {
    let rect = r.rect()?;
    rect_size(rect, big)?;
    let nc = r.u16()? as usize;
    if nc > 56 {
        return Err(bad("too many layer channels"));
    }
    let channels = (0..nc)
        .map(|_| Ok((r.u16()? as i16, r.len(big)?)))
        .collect::<Res<Vec<_>>>()?;
    if r.take(4)? != b"8BIM" {
        return Err(bad("invalid blend signature"));
    }
    let mut key = r.array()?;
    let mut opacity = r.u8()?;
    let clipping = r.u8()? != 0;
    let flags = r.u8()?;
    r.u8()?;
    let mut extra = r.section(false)?;
    let mut md = extra.section(false)?;
    let mask = if md.d.is_empty() {
        None
    } else {
        // Canvas coordinates whatever flag bit 0 says: SAI's reader keeps the
        // rectangle as stored and only remembers the bit.
        let mr = md.rect()?;
        let default = md.u8()?;
        let mf = md.u8()?;
        rect_size(mr, big)?;
        Some((mr, default, mf))
    };
    extra.section(false)?;
    let nl = extra.u8()? as usize;
    let mut name = legacy_name(extra.take(nl)?);
    extra.take((4 - (nl + 1) % 4) % 4)?;
    let mut section = 0;
    let mut fill_opacity = None;
    let mut shapes_off = false;
    // SAI starts from the flags byte's transparency bit; `lspf` replaces it.
    let mut locks = lspf_locks(u32::from(flags & 1));
    while !extra.d.is_empty() {
        if extra.d.len() < 12 && extra.d.iter().all(|&b| b == 0) {
            break;
        }
        let (k, data) = tagged(&mut extra, big)?;
        let mut value = Reader { d: data };
        match &k {
            b"iOpa" => fill_opacity = Some(value.u8()?),
            b"tsly" => shapes_off = data == [0; 4],
            b"lspf" => locks = lspf_locks(value.u32()?),
            b"luni" => {
                let n = value.u32()? as usize;
                let raw = value.take(area(n, 2, 1)?)?;
                let units: Vec<_> = raw
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                name = String::from_utf16_lossy(&units)
                    .trim_end_matches('\0')
                    .into();
            }
            b"lsct" | b"lsdk" => {
                section = value.u32()?;
                if !value.d.is_empty() {
                    if value.take(4)? != b"8BIM" {
                        return Err(bad("invalid section blend signature"));
                    }
                    key = value.array()?;
                }
            }
            _ => {}
        }
    }
    let mut blend = (key != *b"pass").then(|| mode_of(&key));
    let fill_mode = FILL_MODES.into_iter().find(|&m| psd_key(m) == &key);
    if sai1 {
        // Files from SAI 1 (EXIF Software tag): its Shade, Shine and
        // Shade/Shine were written as the linear modes, with or without tsly.
        if matches!(&key, b"lbrn" | b"lddg" | b"lLit") {
            blend = fill_mode;
            opacity = fill_opacity.unwrap_or(opacity);
        }
    } else if shapes_off && TSLY_KEYS.contains(&&key) {
        // Fill keys select their corresponding fill modes. Every key in this
        // range takes its opacity from iOpa, defaulting to 255.
        if fill_mode.is_some() {
            blend = fill_mode;
        }
        opacity = fill_opacity.unwrap_or(255);
    }
    Ok(ReadRecord {
        meta: Record {
            rect,
            channels: Vec::new(),
            blend,
            opacity,
            flags,
            clipping,
            name,
            section,
            locks: lspf_bits(locks),
            mask,
        },
        channels,
    })
}
fn layer_pixels(
    rec: &ReadRecord,
    r: &mut Reader<'_>,
    depth: u16,
    gray: bool,
    big: bool,
) -> Res<PsdLayer> {
    let m = &rec.meta;
    let (w, h) = rect_size(m.rect, big)?;
    let n = area(w, h, 1)?;
    let mut planes: [Option<Vec<u8>>; 4] = [None, None, None, None];
    let mut mask = None;
    for &(id, len) in &rec.channels {
        let data = r.take(len)?;
        match id {
            -2 => {
                if let Some((mr, default, flags)) = m.mask {
                    let (mw, mh) = rect_size(mr, big)?;
                    mask = Some(PsdMask {
                        left: mr[1],
                        top: mr[0],
                        width: mw as u32,
                        height: mh as u32,
                        data: read_channel(data, mw, mh, depth, big)?,
                        default,
                        enabled: flags & 2 == 0,
                        relative: flags & 1 != 0,
                    });
                }
            }
            -1..=2 => {
                let c = if id == -1 { 3 } else { id as usize };
                if planes[c].is_some() {
                    return Err(bad("duplicate layer channel"));
                }
                planes[c] = Some(read_channel(data, w, h, depth, big)?);
            }
            _ => {}
        }
    }
    // Require color planes before allocating RGBA, including on malicious channel-less rectangles.
    if n > 0 && (planes[0].is_none() || (!gray && (planes[1].is_none() || planes[2].is_none()))) {
        return Err(bad("missing layer color channels"));
    }
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(area(n, 4, 1)?)
        .map_err(|_| bad("layer allocation failed"))?;
    for i in 0..n {
        for c in 0..3 {
            rgba.push(
                planes[if gray { 0 } else { c }]
                    .as_ref()
                    .map_or(0, |p| p[i]),
            );
        }
        rgba.push(planes[3].as_ref().map_or(255, |p| p[i]));
    }
    Ok(PsdLayer {
        name: m.name.clone(),
        left: m.rect[1],
        top: m.rect[0],
        width: w as u32,
        height: h as u32,
        rgba,
        opacity: m.opacity,
        blend: m.blend.unwrap_or_default(),
        visible: m.flags & 2 == 0,
        clipping: m.clipping,
        locks: lspf_locks(m.locks),
        mask,
    })
}
pub(super) fn read_layers(
    r: Reader<'_>,
    depth: u16,
    gray: bool,
    big: bool,
    sai1: bool,
    budget: &mut DecodeBudget,
) -> Res<(Vec<PsdNode>, bool)> {
    // Small layer tables (icons, folders) don't repay worker startup.
    read_layers_with(r, depth, gray, big, sai1, budget, 1 << 20)
}

pub(super) fn read_layers_with(
    mut r: Reader<'_>,
    depth: u16,
    gray: bool,
    big: bool,
    sai1: bool,
    budget: &mut DecodeBudget,
    parallel_min: usize,
) -> Res<(Vec<PsdNode>, bool)> {
    if r.d.is_empty() {
        return Ok((Vec::new(), false));
    }
    let count = (r.u16()? as i16).unsigned_abs() as usize;
    let mut recs = Vec::new();
    for _ in 0..count {
        recs.push(read_record(&mut r, big, sai1)?);
    }
    // SAI 2 considers only the bottom record as paper, and only if it has
    // no transparency channel.
    let opaque_bottom = recs
        .first()
        .is_some_and(|r| r.meta.section == 0 && r.channels.iter().all(|&(id, _)| id != -1));
    // Check all rectangles before touching any channel, including masks and
    // layers outside the canvas. Alternate layer sections share this budget.
    let before = budget.0;
    for rec in &recs {
        let (w, h) = rect_size(rec.meta.rect, big)?;
        budget.charge(area(w, h, 4)?)?;
        for &(id, _) in &rec.channels {
            let (w, h) = match id {
                -2 => match rec.meta.mask {
                    Some((rect, _, _)) => rect_size(rect, big)?,
                    None => continue,
                },
                -1..=2 => (w, h),
                _ => continue,
            };
            // Raw samples and the converted 8-bit plane can coexist.
            budget.charge(area(w, h, depth as usize / 8 + 1)?)?;
        }
    }
    let mut stack: Vec<Vec<PsdNode>> = vec![Vec::new()];
    // A decoder panic belongs to its record. Catch it inside the worker,
    // so it cannot escape a join or obscure an earlier format error.
    let decode = |rec: &ReadRecord, input: &mut Reader<'_>| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            layer_pixels(rec, input, depth, gray, big)
        }))
        .unwrap_or_else(|_| Err(bad("layer could not be decoded")))
    };
    let mut accept = |rec: &ReadRecord, layer: PsdLayer| -> Res<()> {
        let node = match rec.meta.section {
            3 => {
                // Bound nesting to keep recursive destruction of public trees safe as well.
                if stack.len() >= 128 {
                    return Err(PsdError::Unsupported("more than 127 nested groups".into()));
                }
                stack.push(Vec::new());
                return Ok(());
            }
            1 | 2 => {
                if stack.len() == 1 {
                    return Err(bad("group without bounding divider"));
                }
                let children = stack.pop().ok_or_else(|| bad("missing group"))?;
                PsdNode::Group(PsdGroup {
                    name: layer.name,
                    opacity: layer.opacity,
                    blend: rec.meta.blend,
                    clipping: layer.clipping,
                    locks: layer.locks,
                    mask: layer.mask,
                    visible: layer.visible,
                    open: rec.meta.section == 1,
                    children,
                })
            }
            0 => PsdNode::Layer(layer),
            _ => return Err(bad("unknown section divider type")),
        };
        stack
            .last_mut()
            .ok_or_else(|| bad("missing group stack"))?
            .push(node);
        Ok(())
    };
    if recs.len() < 2 || before - budget.0 < parallel_min {
        for rec in &recs {
            accept(rec, decode(rec, &mut r)?)?;
        }
    } else {
        // Don't look too far ahead in a corrupt file. A short or
        // overflowing record gets all the remaining bytes: layer_pixels
        // will report the first bad channel in it, in its original order.
        for group in recs.chunks(crate::threads() * 2) {
            let mut inputs = Vec::with_capacity(group.len());
            for rec in group {
                let len = rec
                    .channels
                    .iter()
                    .fold(0usize, |n, &(_, len)| n.saturating_add(len));
                let (input, rest) = r.d.split_at(len.min(r.d.len()));
                inputs.push(input);
                r.d = rest;
            }
            let results = crate::par_map(group.len(), |i| {
                decode(&group[i], &mut Reader { d: inputs[i] })
            });
            // Check structure between decode results, just as in the
            // serial reader. Collecting a Result<Vec<_>> would reorder
            // an earlier group error and a later channel error.
            for (rec, layer) in group.iter().zip(results) {
                accept(rec, layer?)?;
            }
        }
    }
    if stack.len() != 1 {
        return Err(bad("unclosed group"));
    }
    if r.d.len() as u64 > MAX_LAYER_INFO_PADDING || r.d.iter().any(|&b| b != 0) {
        return Err(bad("extra layer info bytes"));
    }
    let layers = stack.pop().ok_or_else(|| bad("missing layer tree"))?;
    Ok((layers, opaque_bottom))
}

/// SAI 2 uses a single-color, canvas-sized bottom layer as the paper color
/// if it has no transparency channel. It ignores the other layer properties
/// and drops the layer.
fn take_paper(layers: &mut Vec<PsdNode>, opaque_bottom: bool, w: u32, h: u32) -> Option<[u8; 3]> {
    let Some(PsdNode::Layer(l)) = layers.first() else {
        return None;
    };
    if !opaque_bottom || (l.left, l.top, l.width, l.height) != (0, 0, w, h) || l.rgba.len() < 4 {
        return None;
    }
    let first = [l.rgba[0], l.rgba[1], l.rgba[2], l.rgba[3]];
    if first[3] != 255 || l.rgba.as_chunks::<4>().0.iter().any(|p| *p != first) {
        return None;
    }
    layers.remove(0);
    Some([first[0], first[1], first[2]])
}
fn composite(
    r: &mut Reader<'_>,
    h: &Header,
    use_extra_alpha: bool,
    materialize: bool,
) -> Res<Vec<u8>> {
    let Header {
        width,
        height,
        depth,
        channels,
        gray,
        big,
    } = *h;
    let (w, h) = (width as usize, height as usize);
    let comp = r.u16()?;
    let rows = area(h, channels, 1)?;
    let counts = if comp == 1 {
        read_counts(r, rows, big)?
    } else {
        Vec::new()
    };
    let raw = unpack(
        comp,
        r.d,
        &counts,
        rows,
        area(w, depth as usize / 8, 1)?,
        depth,
    )?;
    let n = area(w, h, 1)?;
    let bytes = area(n, 4, 1)?;
    // Layered document imports discard the merged pixels. Still unpack
    // all rows and validate every length, including a corrupt last row.
    if !materialize {
        return Ok(Vec::new());
    }
    let planes = samples(&raw, depth);
    let colors = if gray { 1 } else { 3 };
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .map_err(|_| bad("composite allocation failed"))?;
    for i in 0..n {
        for c in 0..3 {
            rgba.push(planes[if gray { i } else { c * n + i }]);
        }
        rgba.push(if use_extra_alpha && channels > colors {
            planes[colors * n + i]
        } else {
            255
        });
    }
    Ok(rgba)
}

/// SAI 2 checks IFD0's Software tag in the EXIF resource
/// (0x0422, little-endian TIFF, at most 64 KiB) for "PaintTool SAI 1.0"
/// and then reads Shade/Shine the SAI 1 way.
fn sai1_exif(data: &[u8]) -> Option<bool> {
    if !data.starts_with(b"II*\0") || data.len() > 65536 {
        return None;
    }
    let offset = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?) as usize;
    let ifd = data.get(offset..)?;
    let count = u16::from_le_bytes(ifd.get(..2)?.try_into().ok()?) as usize;
    for entry in ifd.get(2..)?.as_chunks::<12>().0.iter().take(count) {
        if entry[..2] == 0x131u16.to_le_bytes() {
            let offset = u32::from_le_bytes(entry[8..].try_into().ok()?) as usize;
            if data.get(offset..)?.starts_with(b"PaintTool SAI 1.0\0") {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// SAI 2 and sumi use image resources to identify SAI 1 blend modes and read
/// the resolution and display units.
#[derive(Default)]
struct Resources {
    sai1: bool,
    resolution: Option<u32>,
    display_units: [u8; 2],
}

impl Resources {
    fn read_resolution(&mut self, horizontal: [u8; 8]) {
        let ppi = u32::from_be_bytes(horizontal[..4].try_into().unwrap());
        self.resolution = Some((f64::from(ppi) / 2.54).round() as u32);
        self.display_units = [
            u8::from(horizontal[6..8] == 1u16.to_be_bytes()),
            u8::from(horizontal[4..6] == 2u16.to_be_bytes()),
        ];
    }
}
/// Unreadable resources are skipped: what was found before them is kept.
fn read_resources(mut r: Reader<'_>, out: &mut Resources) -> Res<()> {
    while !r.d.is_empty() && r.take(4)? == b"8BIM" {
        let id = r.u16()?;
        let name = r.u8()? as usize;
        r.take(name + (name + 1) % 2)?;
        let data = r.section(false)?.d;
        match id {
            0x3ED if data.len() >= 16 => {
                out.read_resolution(data[..8].try_into().unwrap());
            }
            0x422 if sai1_exif(data) == Some(true) => out.sai1 = true,
            _ => {}
        }
        r.take(data.len() % 2)?;
    }
    Ok(())
}

/// Decode RGB/grayscale, 8/16-bit PSD or PSB. Samples are rounded to RGBA8,
/// without color-profile conversion; unknown blend modes become Normal.
/// Only the merged image of a PSD/PSB (straight RGBA8 with its size), for
/// previews. Only the selected layer count is needed from the layer data.
pub fn decode_composite(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), PsdError> {
    let mut r = Reader { d: bytes };
    let h = header(&mut r)?;
    r.section(false)?;
    r.section(false)?;
    let lm = r.section(h.big)?.d;
    let mut use_extra_alpha = h.channels > if h.gray { 1 } else { 3 };
    if use_extra_alpha && !lm.is_empty() {
        let mut cursor = std::io::Cursor::new(lm);
        let end = select_layer_section(&mut cursor, h.big, h.depth, lm.len() as u64)?;
        let mut table = Reader {
            d: &lm[cursor.position() as usize..end as usize],
        };
        // Without layer records the merged image is also the sole raster layer.
        use_extra_alpha = table.d.is_empty() || (table.u16()? as i16) <= 0;
    }
    let rgba = composite(&mut r, &h, use_extra_alpha, true)?;
    Ok((h.width, h.height, rgba))
}

struct Header {
    big: bool,
    channels: usize,
    width: u32,
    height: u32,
    depth: u16,
    gray: bool,
}

fn header(r: &mut Reader) -> Result<Header, PsdError> {
    if r.take(4)? != b"8BPS" {
        return Err(bad("wrong signature"));
    }
    let big = match r.u16()? {
        1 => false,
        2 => true,
        v => return Err(PsdError::Unsupported(format!("version {v}"))),
    };
    r.take(6)?;
    let channels = r.u16()? as usize;
    let height = r.u32()?;
    let width = r.u32()?;
    dimensions(width, height, big, true)?;
    if area(width as usize, height as usize, 1)? > sumi_core::io::MAX_IMAGE_PIXELS {
        return Err(bad(&format!(
            "canvas exceeds {} pixels",
            sumi_core::io::MAX_IMAGE_PIXELS
        )));
    }
    let depth = r.u16()?;
    let mode = r.u16()?;
    if !matches!(depth, 8 | 16) || !matches!(mode, 1 | 3) {
        return Err(PsdError::Unsupported(format!(
            "depth {depth}, color mode {mode}"
        )));
    }
    let gray = mode == 1;
    if channels < if gray { 1 } else { 3 } || channels > 56 {
        return Err(bad("invalid composite channel count"));
    }
    Ok(Header {
        big,
        channels,
        width,
        height,
        depth,
        gray,
    })
}

pub fn decode(bytes: &[u8]) -> Result<PsdImage, PsdError> {
    decode_image(bytes, true)
}

/// Only the document importer can omit the composite. Previews and
/// callers of the interchange API are entitled to the original pixels.
pub(crate) fn decode_for_document(bytes: &[u8]) -> Res<PsdImage> {
    decode_image(bytes, false)
}

fn decode_image(bytes: &[u8], keep_composite: bool) -> Res<PsdImage> {
    let mut r = Reader { d: bytes };
    let h = header(&mut r)?;
    let Header {
        big,
        channels,
        width,
        height,
        depth,
        gray,
    } = h;
    let mut budget = DecodeBudget::for_file(bytes.len());
    budget.charge(area(
        width as usize,
        height as usize,
        channels * (depth as usize / 8 + 1) + 4,
    )?)?;
    r.section(false)?;
    let mut res = Resources::default();
    let _ = read_resources(r.section(false)?, &mut res);
    let sai1 = res.sai1;
    let mut lm = r.section(big)?;
    let mut layers = Vec::new();
    let mut opaque_bottom = false;
    if !lm.d.is_empty() {
        (layers, opaque_bottom) =
            read_layers(lm.section(big)?, depth, gray, big, sai1, &mut budget)?;
        lm.section(false)?;
        while !lm.d.is_empty() {
            // Global tagged blocks may be padded to four bytes, unlike layer tags.
            for _ in 0..3 {
                if lm.d.first() == Some(&0) {
                    lm.take(1)?;
                } else {
                    break;
                }
            }
            if lm.d.len() < 12 && lm.d.iter().all(|&b| b == 0) {
                break;
            }
            let (key, data) = tagged(&mut lm, big)?;
            if (depth == 16 && key == *b"Lr16") || (depth == 8 && key == *b"Layr") {
                (layers, opaque_bottom) =
                    read_layers(Reader { d: data }, depth, gray, big, sai1, &mut budget)?;
            }
        }
    }
    // Only a file without any layer record gets its composite as a layer;
    // a paper-only SAI file stays without layers.
    let flat = layers.is_empty();
    let composite = composite(&mut r, &h, true, keep_composite || flat)?;
    let background = take_paper(&mut layers, opaque_bottom, width, height);
    if flat {
        budget.charge(composite.len())?;
        layers.push(PsdNode::Layer(PsdLayer {
            name: "Background".into(),
            left: 0,
            top: 0,
            width,
            height,
            rgba: composite.clone(),
            opacity: 255,
            blend: BlendMode::Normal,
            visible: true,
            clipping: false,
            locks: Locks::default(),
            mask: None,
        }));
    }
    Ok(PsdImage {
        width,
        height,
        layers,
        composite,
        background,
        resolution: res.resolution,
        display_units: res.display_units,
    })
}
