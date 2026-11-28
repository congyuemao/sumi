//! Hinted ("将轮廓对齐到像素边界") glyph outlines from GDI, as in SAI 2.
//! Create the font with `lfHeight = +round(size)` and use tmAscent and tmDescent
//! unscaled. Request GGO_NATIVE outlines from GetGlyphOutlineW with an identity
//! MAT2 and GGO_UNHINTED cleared. Use gmCellIncX for the advance. Request bold
//! and italic through LOGFONT so GDI can simulate them. For vertical text,
//! prefix the face name with `@`.
//!
//! Outlines stay in pixels, y up, relative to the glyph origin on the
//! baseline, so the existing coverage rasterizer can place them with scale 1.
use ab_glyph::{Outline, OutlineCurve, Point, Rect, point};
use std::ffi::c_void;
use std::ptr;

type Handle = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct GlyphMetrics {
    black_box: [u32; 2],
    origin: [i32; 2],
    cell_inc_x: i16,
    cell_inc_y: i16,
}

/// TEXTMETRICW.
#[repr(C)]
#[derive(Default)]
struct TextMetrics {
    height: i32,
    ascent: i32,
    descent: i32,
    other: [i32; 8],
    chars: [u16; 4],
    flags: [u8; 5],
}

/// GCP_RESULTSW.
#[repr(C)]
struct Placement {
    size: u32,
    out_string: *mut u16,
    order: *mut u32,
    dx: *mut i32,
    caret: *mut i32,
    class: *mut u8,
    glyphs: *mut u16,
    count: u32,
    max_fit: i32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: Handle) -> Handle;
    #[allow(clippy::too_many_arguments)]
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> Handle;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
    fn DeleteDC(dc: Handle) -> i32;
    fn GetTextMetricsW(dc: Handle, metrics: *mut TextMetrics) -> i32;
    fn GetGlyphIndicesW(
        dc: Handle,
        text: *const u16,
        len: i32,
        glyphs: *mut u16,
        flags: u32,
    ) -> u32;
    fn GetCharacterPlacementW(
        dc: Handle,
        text: *const u16,
        len: i32,
        extent: i32,
        results: *mut Placement,
        flags: u32,
    ) -> u32;
    fn GetGlyphOutlineW(
        dc: Handle,
        ch: u32,
        format: u32,
        metrics: *mut GlyphMetrics,
        len: u32,
        buffer: *mut c_void,
        matrix: *const [i32; 4],
    ) -> u32;
}

const GGO_NATIVE: u32 = 2;
const GGO_GLYPH_INDEX: u32 = 0x80;
const GCP_GLYPHSHAPE: u32 = 0x10;
const GDI_ERROR: u32 = u32::MAX;
const DEFAULT_CHARSET: u32 = 1;
/// MAT2 identity: eM11 = eM22 = 1.0 in 16.16.
const IDENTITY: [i32; 4] = [1 << 16, 0, 0, 1 << 16];

/// One GDI font selected into its own memory DC.
pub(super) struct Font {
    dc: Handle,
    font: Handle,
    previous: Handle,
    pub ascent: f32,
    pub descent: f32,
}

/// One character: its hinted outline (None for blank glyphs) and advance.
pub(super) struct Glyph {
    pub outline: Option<Outline>,
    pub advance: f32,
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: the handles belong to this value; the font is deselected
        // before it is deleted.
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.dc, self.previous);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            DeleteDC(self.dc);
        }
    }
}

impl Font {
    /// `height` is SAI's rounded pixel size (cell height, at least 1).
    pub(super) fn new(
        face: &str,
        bold: bool,
        italic: bool,
        vertical: bool,
        height: i32,
    ) -> Option<Self> {
        let name: Vec<u16> = vertical
            .then_some(u16::from(b'@'))
            .into_iter()
            .chain(face.encode_utf16())
            .take(31)
            .chain([0])
            .collect();
        // SAFETY: a NULL DC asks for a memory DC; `name` is NUL-terminated
        // and outlives the call. Partial results are released by Drop.
        unsafe {
            let dc = CreateCompatibleDC(ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut font = Self {
                dc,
                font: CreateFontW(
                    height.max(1),
                    0,
                    0,
                    0,
                    if bold { 700 } else { 0 },
                    u32::from(italic),
                    0,
                    0,
                    DEFAULT_CHARSET,
                    0,
                    0,
                    0,
                    0,
                    name.as_ptr(),
                ),
                previous: ptr::null_mut(),
                ascent: 0.,
                descent: 0.,
            };
            if font.font.is_null() {
                return None;
            }
            font.previous = SelectObject(dc, font.font);
            let mut metrics = TextMetrics::default();
            if font.previous.is_null() || GetTextMetricsW(dc, &mut metrics) == 0 {
                return None;
            }
            font.ascent = metrics.ascent as f32;
            font.descent = metrics.descent as f32;
            Some(font)
        }
    }

    /// GetGlyphOutlineW takes UTF-16 units; characters outside the BMP go
    /// through their glyph index.
    fn request(&self, ch: char) -> Option<(u32, u32)> {
        if (ch as u32) <= 0xffff {
            const GGI_MARK_NONEXISTING_GLYPHS: u32 = 1;
            let mut index = 0;
            // SAFETY: one BMP code unit and one writable glyph index.
            let count = unsafe {
                GetGlyphIndicesW(
                    self.dc,
                    &(ch as u16),
                    1,
                    &mut index,
                    GGI_MARK_NONEXISTING_GLYPHS,
                )
            };
            return (count == 1 && index != u16::MAX && index != 0)
                .then_some((ch as u32, GGO_NATIVE));
        }
        let mut units = [0; 2];
        ch.encode_utf16(&mut units);
        let mut glyphs = [0u16; 2];
        let mut placement = Placement {
            size: size_of::<Placement>() as u32,
            out_string: ptr::null_mut(),
            order: ptr::null_mut(),
            dx: ptr::null_mut(),
            caret: ptr::null_mut(),
            class: ptr::null_mut(),
            glyphs: glyphs.as_mut_ptr(),
            count: 2,
            max_fit: 0,
        };
        // SAFETY: both buffers hold two UTF-16 units; other outputs are NULL.
        let ok = unsafe {
            GetCharacterPlacementW(
                self.dc,
                units.as_ptr(),
                2,
                0,
                &mut placement,
                GCP_GLYPHSHAPE,
            )
        };
        (ok != 0 && placement.count == 1 && glyphs[0] != 0 && glyphs[0] != u16::MAX)
            .then_some((u32::from(glyphs[0]), GGO_NATIVE | GGO_GLYPH_INDEX))
    }

    pub(super) fn glyph(&self, ch: char) -> Option<Glyph> {
        let (id, format) = self.request(ch)?;
        self.outline(id, format)
    }

    pub(super) fn missing_glyph(&self) -> Option<Glyph> {
        self.outline(0, GGO_NATIVE | GGO_GLYPH_INDEX)
    }

    fn outline(&self, id: u32, format: u32) -> Option<Glyph> {
        let mut gm = GlyphMetrics::default();
        // SAFETY: a zero-length query only fills the metrics and returns
        // the buffer size.
        let len = unsafe {
            GetGlyphOutlineW(self.dc, id, format, &mut gm, 0, ptr::null_mut(), &IDENTITY)
        };
        if len == GDI_ERROR || len > 16 << 20 {
            return None;
        }
        let outline = if len == 0 {
            None
        } else {
            let mut buf = vec![0u8; len as usize];
            // SAFETY: the buffer is exactly the size GDI asked for.
            let got = unsafe {
                GetGlyphOutlineW(
                    self.dc,
                    id,
                    format,
                    &mut gm,
                    len,
                    buf.as_mut_ptr().cast(),
                    &IDENTITY,
                )
            };
            if got != len {
                return None;
            }
            parse_outline(&buf)
        };
        Some(Glyph {
            outline,
            advance: f32::from(gm.cell_inc_x),
        })
    }
}

fn fixed_point(bytes: &[u8]) -> Option<Point> {
    let coord = |b: &[u8]| Some(i32::from_le_bytes(b.try_into().ok()?) as f32 / 65536.);
    Some(point(coord(bytes.get(..4)?)?, coord(bytes.get(4..8)?)?))
}

/// TTPOLYGONHEADER / TTPOLYCURVE records into closed contours. Bounds come
/// from the points (control points bound their curves).
pub(super) fn parse_outline(mut bytes: &[u8]) -> Option<Outline> {
    const TT_POLYGON_TYPE: u32 = 24;
    let mut curves = Vec::new();
    let mut points = Vec::new();
    while !bytes.is_empty() {
        let len = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        if len < 16 || bytes.get(4..8)? != TT_POLYGON_TYPE.to_le_bytes() {
            return None;
        }
        let start = fixed_point(bytes.get(8..16)?)?;
        points.push(start);
        let mut from = start;
        let mut record = bytes.get(16..len)?;
        while !record.is_empty() {
            let kind = u16::from_le_bytes(record.get(..2)?.try_into().ok()?);
            let count = u16::from_le_bytes(record.get(2..4)?.try_into().ok()?) as usize;
            let pts: Vec<Point> = record
                .get(4..4 + 8 * count)?
                .as_chunks::<8>()
                .0
                .iter()
                .map(|p| fixed_point(p))
                .collect::<Option<_>>()?;
            points.extend(&pts);
            match kind {
                // TT_PRIM_LINE
                1 if count > 0 => {
                    for &to in &pts {
                        curves.push(OutlineCurve::Line(from, to));
                        from = to;
                    }
                }
                // TT_PRIM_QSPLINE: on-curve points are the midpoints between
                // consecutive controls; the last point is on the curve.
                2 if count >= 2 => {
                    for i in 0..count - 1 {
                        let (control, next) = (pts[i], pts[i + 1]);
                        let to = if i + 2 == count {
                            next
                        } else {
                            point((control.x + next.x) / 2., (control.y + next.y) / 2.)
                        };
                        curves.push(OutlineCurve::Quad(from, control, to));
                        from = to;
                    }
                }
                // TT_PRIM_CSPLINE
                3 if count > 0 && count.is_multiple_of(3) => {
                    for &[a, b, c] in pts.as_chunks::<3>().0 {
                        curves.push(OutlineCurve::Cubic(from, a, b, c));
                        from = c;
                    }
                }
                _ => return None,
            }
            record = &record[4 + 8 * count..];
        }
        if from != start {
            curves.push(OutlineCurve::Line(from, start));
        }
        bytes = &bytes[len..];
    }
    let first = *points.first()?;
    let (mut lo, mut hi) = (first, first);
    for p in &points {
        lo = point(lo.x.min(p.x), lo.y.min(p.y));
        hi = point(hi.x.max(p.x), hi.y.max(p.y));
    }
    // ab_glyph's bounds put the top (largest y, y up) in `min`.
    Some(Outline {
        bounds: Rect {
            min: point(lo.x, hi.y),
            max: point(hi.x, lo.y),
        },
        curves,
    })
}
