use super::{TextLayer, TextRun};
use crate::Color;

impl TextLayer {
    /// SAI's layer-wide "将轮廓对齐到像素边界" flag: header flag byte 1,
    /// right after vertical. It lives in the original block
    /// header, which [`to_bytes`] keeps.
    pub fn hinted(&self) -> bool {
        self.extra.get(21).is_some_and(|&flag| flag != 0)
    }

    /// Set the hint flag, first giving a new layer a header to hold it.
    pub fn set_hinted(&mut self, on: bool) {
        if self.hinted() == on {
            return;
        }
        if self.extra.len() < 24 {
            self.extra = to_bytes(self);
        }
        self.extra[21] = u8::from(on);
    }
}

pub(crate) const MAX_CHARS: usize = 65_536;
/// Bound on the summed squared glyph sizes of one text layer (8192²).
const MAX_RASTER_WORK: f64 = (1u64 << 26) as f64;
pub(crate) const MAX_RUNS: usize = 4096;
const MAX_FONTS: usize = 256;
/// Longest font name, in UTF-16 units.
const MAX_FONT_NAME: usize = 256;
const MAX_RECORDS: usize = 4096;

/// Whether [`parse`] takes text of these runs back once it is saved: it
/// bounds the characters, the runs, the fonts and the area of all glyphs.
/// Every command that makes text asks this first, because a layer over a
/// limit would draw and save, and then come back blank.
pub(crate) fn fits(runs: &[TextRun]) -> bool {
    let fonts: std::collections::HashSet<&str> = runs.iter().map(|r| r.font.as_str()).collect();
    let chars = |r: &TextRun| r.text.chars().count();
    let drawn = |r: &TextRun| r.text.chars().filter(|c| !c.is_whitespace()).count();
    let work: f64 = runs
        .iter()
        .map(|r| f64::from(r.size).powi(2) * drawn(r) as f64)
        .sum();
    runs.len() <= MAX_RUNS
        && runs.iter().map(chars).sum::<usize>() <= MAX_CHARS
        && fonts.len() <= MAX_FONTS
        && (fonts.iter()).all(|f| f.encode_utf16().count() <= MAX_FONT_NAME)
        && work <= MAX_RASTER_WORK
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let v = self.0.get(..n)?;
        self.0 = &self.0[n..];
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
}

/// Read terminated, length-prefixed records, rejecting incomplete tails.
fn records(mut r: Reader<'_>) -> Option<Vec<([u8; 4], &[u8])>> {
    let mut out = Vec::new();
    loop {
        let tag: [u8; 4] = r.take(4)?.try_into().ok()?;
        if tag == [0; 4] {
            return r.0.is_empty().then_some(out);
        }
        let n = r.u32()? as usize;
        if out.len() == MAX_RECORDS {
            return None;
        }
        out.push((tag, r.take(n)?));
    }
}

/// Parse a complete `.sai2` text table payload without panicking on bad lengths.
pub fn parse(data: &[u8]) -> Option<TextLayer> {
    if data.len() as u64 > crate::io::MAX_SETTINGS_BYTES {
        return None;
    }
    let mut r = Reader(data);
    if r.take(4)? != b"text" {
        return None;
    }
    let mut origin = [r.f64()?, r.f64()?];
    if origin.iter().any(|v| !v.is_finite()) {
        return None;
    }
    for v in &mut origin {
        *v = v.clamp(-1e7, 1e7);
    }
    let flags = r.take(4)?;
    let mut layer = TextLayer {
        origin,
        vertical: flags[0] & 1 != 0,
        matrix: [1., 0., 0., 1.],
        runs: Vec::new(),
        extra: Vec::new(),
    };
    let (mut matrix, mut content) = (false, false);
    for (tag, body) in records(r)? {
        match &tag {
            b"tvec" => {
                if matrix {
                    return None;
                }
                let mut r = Reader(body);
                layer.matrix = [r.f64()?, r.f64()?, r.f64()?, r.f64()?];
                if layer.matrix.iter().any(|v| !v.is_finite()) {
                    return None;
                }
                matrix = true;
            }
            b"data" => {
                if content {
                    return None;
                }
                content = true;
                if body.is_empty() {
                    continue;
                }
                let mut r = Reader(body);
                let count = r.u32()? as usize;
                if count > MAX_FONTS || count > r.0.len() / 4 {
                    return None;
                }
                let mut fonts = Vec::new();
                for _ in 0..count {
                    let n = u16::from_le_bytes(r.take(2)?.try_into().ok()?) as usize;
                    if n > MAX_FONT_NAME {
                        return None;
                    }
                    let units: Vec<_> = r
                        .take(n * 2)?
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| u16::from_le_bytes([b[0], b[1]]))
                        .collect();
                    fonts.push(String::from_utf16(&units).ok()?);
                    if r.take(2)? != [0, 0] {
                        return None;
                    }
                }
                let blocks = records(r)?;
                let stream = blocks.iter().find(|(t, _)| t == b"text")?.1;
                if stream.len() % 4 != 0 || stream.len() / 4 > MAX_CHARS * 8 {
                    return None;
                }
                let mut run = TextRun {
                    text: String::new(),
                    font: String::new(),
                    size: 0.01,
                    color: Color::BLACK,
                    bold: false,
                    italic: false,
                };
                let mut chars = 0;
                let mut raster_work = 0f64;
                for bytes in stream.as_chunks::<4>().0 {
                    let word = u32::from_le_bytes(*bytes);
                    let value = word & 0xffffff;
                    match word >> 24 {
                        1 => run.font = fonts.get(value as usize)?.clone(),
                        2 => {
                            run.bold = value & 4 != 0;
                            run.italic = value & 8 != 0;
                        }
                        3 => run.size = (value as f32).clamp(0.01, 1000.),
                        5 => run.size = (value as f32 / 100.).clamp(0.01, 1000.),
                        4 => {
                            run.color =
                                Color([(value >> 16) as u8, (value >> 8) as u8, value as u8])
                        }
                        0 if value != 0 => {
                            chars += 1;
                            if chars > MAX_CHARS {
                                return None;
                            }
                            let ch = char::from_u32(value)?;
                            // A tiny transform can place thousands of large glyphs
                            // on the canvas; character count alone cannot bound raster work.
                            if !ch.is_whitespace() {
                                raster_work += f64::from(run.size).powi(2);
                                if raster_work > MAX_RASTER_WORK {
                                    return None;
                                }
                            }
                            if let Some(last) = layer.runs.last_mut().filter(|last| {
                                last.font == run.font
                                    && last.size == run.size
                                    && last.color == run.color
                                    && last.bold == run.bold
                                    && last.italic == run.italic
                            }) {
                                last.text.push(ch);
                            } else {
                                if layer.runs.len() == MAX_RUNS {
                                    return None;
                                }
                                let mut next = run.clone();
                                next.text.push(ch);
                                layer.runs.push(next);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if !matrix || !content {
        return None;
    }
    layer.extra = data.to_vec();
    Some(layer)
}

fn record(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    out.extend(tag);
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
}

fn content(layer: &TextLayer) -> Vec<u8> {
    let mut out = Vec::new();
    if layer.runs.iter().all(|r| r.text.is_empty()) {
        return out;
    }
    let mut fonts = Vec::new();
    for r in &layer.runs {
        if !fonts.contains(&r.font.as_str()) {
            fonts.push(r.font.as_str());
        }
    }
    out.extend((fonts.len() as u32).to_le_bytes());
    for f in &fonts {
        let units: Vec<_> = f.encode_utf16().take(u16::MAX as usize).collect();
        out.extend((units.len() as u16).to_le_bytes());
        for u in units {
            out.extend(u.to_le_bytes());
        }
        out.extend([0, 0]);
    }
    let mut stream = Vec::new();
    let mut previous = [u32::MAX, 0, 0, 0];
    for run in &layer.runs {
        if run.text.is_empty() {
            continue;
        }
        let [r, g, b] = run.color.0;
        let values = [
            fonts.iter().position(|f| *f == run.font).unwrap_or(0) as u32,
            u32::from(run.bold) * 4 + u32::from(run.italic) * 8,
            (run.size * 100.).round().clamp(0., 0xffffff as f32) as u32,
            (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
        ];
        for (i, tag) in [1, 2, 5, 4].into_iter().enumerate() {
            if previous[i] != values[i] {
                stream.extend(((tag << 24) | values[i]).to_le_bytes());
            }
        }
        previous = values;
        for c in run.text.chars() {
            stream.extend((c as u32).to_le_bytes());
        }
    }
    record(&mut out, b"text", &stream);
    out.extend([0; 4]);
    out
}

/// Encode attributes only on changes; retain original opaque records and flags.
pub fn to_bytes(layer: &TextLayer) -> Vec<u8> {
    let original = parse(&layer.extra);
    let mut out = b"text".to_vec();
    for v in layer.origin {
        out.extend(v.to_le_bytes());
    }
    let mut flags = original
        .as_ref()
        .map_or([0, u8::from(layer.hinted()), 1, 100], |_| {
            layer.extra[20..24].try_into().unwrap()
        });
    flags[0] = (flags[0] & !1) | u8::from(layer.vertical);
    out.extend(flags);
    let matrix: Vec<_> = layer.matrix.iter().flat_map(|v| v.to_le_bytes()).collect();
    if let Some(old) = original {
        for (tag, body) in records(Reader(&layer.extra[24..])).unwrap_or_default() {
            match &tag {
                b"tvec" => {
                    let mut b = matrix.clone();
                    b.extend(&body[32..]);
                    record(&mut out, &tag, &b);
                }
                b"data" if old.runs != layer.runs => record(&mut out, &tag, &content(layer)),
                _ => record(&mut out, &tag, body),
            }
        }
    } else {
        record(&mut out, b"tvec", &matrix);
        record(&mut out, b"data", &content(layer));
    }
    out.extend([0; 4]);
    out
}
