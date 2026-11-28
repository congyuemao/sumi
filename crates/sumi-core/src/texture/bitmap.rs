use super::{Texture, le16, le32};
use std::io::{Read, Seek, SeekFrom};

pub(super) struct BmpLayout {
    off: usize,
    row: usize,
    pub(super) width: usize,
    pub(super) height: usize,
    bits: u32,
    bottom_up: bool,
}

impl BmpLayout {
    pub(super) fn from_file(file: &mut std::fs::File) -> Option<Self> {
        let mut header = [0; 34];
        file.read_exact(&mut header).ok()?;
        Self::read(&header, file.metadata().ok()?.len())
    }

    fn is_bristle(&self) -> bool {
        self.width == 63 && self.height == 63 && matches!(self.bits, 24 | 32)
    }

    fn read(header: &[u8], file_len: u64) -> Option<Self> {
        if header.get(..2)? != b"BM" || !matches!(le32(header, 30)?, 0 | 3) {
            return None;
        }
        let off = usize::try_from(le32(header, 10)?).ok()?;
        let width = usize::try_from(le32(header, 18)?).ok()?;
        let h = le32(header, 22)?;
        let height = h.unsigned_abs() as usize;
        let bits = le16(header, 28)?;
        if !(1..=8192).contains(&width)
            || !(1..=8192).contains(&height)
            || !matches!(bits, 8 | 24 | 32)
        {
            return None;
        }
        let row = (width * bits as usize).div_ceil(32) * 4;
        (off.checked_add(row * height)? as u64 <= file_len).then_some(Self {
            off,
            row,
            width,
            height,
            bits,
            bottom_up: h > 0,
        })
    }
}

impl Texture {
    /// Decode palette indices directly to preserve SAI values, or RGB as gray.
    pub fn from_bmp(b: &[u8]) -> Option<Self> {
        let BmpLayout {
            off,
            row,
            width,
            height,
            bits,
            bottom_up,
        } = BmpLayout::read(b, b.len() as u64)?;
        let mut gray = vec![0u8; width * height];
        let lum = |r: u8, g: u8, bl: u8| {
            ((r as u32 * 77 + g as u32 * 150 + bl as u32 * 29 + 128) >> 8) as u8
        };
        for y in 0..height {
            let src = if bottom_up { height - 1 - y } else { y };
            let line = b.get(off + src * row..off + src * row + row)?;
            for x in 0..width {
                gray[y * width + x] = match bits {
                    8 => line[x],
                    24 => lum(line[x * 3 + 2], line[x * 3 + 1], line[x * 3]),
                    32 => lum(line[x * 4 + 2], line[x * 4 + 1], line[x * 4]),
                    _ => return None,
                };
            }
        }
        Some(Self {
            width,
            height,
            gray,
        })
    }

    /// Encode padded, bottom-up 8-bit rows with an identity gray palette.
    pub fn to_bmp(&self) -> Vec<u8> {
        let row = self.width.div_ceil(4) * 4;
        let off = 14 + 40 + 256 * 4;
        let size = off + row * self.height;
        let mut b = Vec::with_capacity(size);
        b.extend_from_slice(b"BM");
        for v in [
            size as u32,
            0,
            off as u32,
            40,
            self.width as u32,
            self.height as u32,
        ] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&8u16.to_le_bytes());
        for v in [0u32, (row * self.height) as u32, 2835, 2835, 256, 256] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for i in 0..=255u8 {
            b.extend_from_slice(&[i, i, i, 0]);
        }

        for y in (0..self.height).rev() {
            b.extend_from_slice(&self.gray[y * self.width..(y + 1) * self.width]);
            b.resize(b.len() + row - self.width, 0);
        }
        b
    }

    fn at(&self, x: i64, y: i64) -> u32 {
        let x = x.rem_euclid(self.width as i64) as usize;
        let y = y.rem_euclid(self.height as i64) as usize;
        self.gray[y * self.width + x] as u32
    }

    /// Average covered area in 1/256 pixel units to avoid downsampling aliasing.
    fn area(&self, u0: i64, v0: i64, u1: i64, v1: i64) -> u32 {
        let (mut sum, mut total) = (0u64, 0u64);
        for j in v0.div_euclid(256)..(v1 + 255).div_euclid(256) {
            let wy = (v1.min((j + 1) * 256) - v0.max(j * 256)).max(0) as u64;
            for i in u0.div_euclid(256)..(u1 + 255).div_euclid(256) {
                let wx = (u1.min((i + 1) * 256) - u0.max(i * 256)).max(0) as u64;
                sum += self.at(i, j) as u64 * wx * wy;
                total += wx * wy;
            }
        }
        sum.checked_div(total).unwrap_or(0) as u32
    }

    /// Truncate Q14 weights at each stage to match SAI enlargement.
    fn bilinear(&self, u: i64, v: i64) -> u32 {
        let (x, y) = (u >> 16, v >> 16);
        let (fx, fy) = ((u & 0xffff) as u32 >> 2, (v & 0xffff) as u32 >> 2);
        let row = |y| (self.at(x, y) * (0x4000 - fx) + self.at(x + 1, y) * fx) >> 14;
        (row(y) * (0x4000 - fy) + row(y + 1) * fy) >> 14
    }
}

/// Sample a canvas region at percentage scale, anchored to its origin.
/// Restart stepping at each 32-pixel block to preserve SAI rounding.
pub fn sample(tex: &Texture, scale: u16, x0: i32, y0: i32, w: usize, h: usize) -> Vec<u8> {
    let s = scale.clamp(10, 500) as f64 / 100.0;
    let axis = |size: usize| {
        let scaled = ((size as f64 * s) as i64).max(1);
        let ratio = size as f64 / scaled as f64;
        (scaled, ratio, ratio.max(1.0))
    };
    let (sw, rx, bx) = axis(tex.width);
    let (sh, ry, by) = axis(tex.height);
    let up = (tex.width as i64) < sw;
    let up_y = (tex.height as i64) < sh;

    let start = |p: i32, ratio: f64, boxw: f64, size: usize| {
        let block = p.div_euclid(32) * 32;
        let u = (((block as f64 + 0.5) * ratio - boxw * 0.5) * 256.0) as i64;
        (block, u.rem_euclid(size as i64 * 256))
    };
    let mut out = vec![0u8; w * h];
    for row in 0..h {
        let y = y0 + row as i32;
        let (by0, v0) = start(y, ry, by, tex.height);
        let v = v0 + (y - by0) as i64 * (ry * 256.0) as i64;
        for col in 0..w {
            let x = x0 + col as i32;
            let (bx0, u0) = start(x, rx, bx, tex.width);
            let u = u0 + (x - bx0) as i64 * (rx * 256.0) as i64;
            out[row * w + col] = if up || up_y {
                let su = u0 * 256 + (x - bx0) as i64 * (rx * 65536.0) as i64;
                let sv = v0 * 256 + (y - by0) as i64 * (ry * 65536.0) as i64;
                tex.bilinear(su, sv)
            } else {
                tex.area(u, v, u + (bx * 256.0) as i64, v + (by * 256.0) as i64)
            } as u8;
        }
    }
    out
}

/// Extract at most 63 dark pixels from a 63 by 63, 24/32-bit BMP.
/// Coordinates are (x - 31, y - 31) / 31 with y pointing down.
pub fn hairs_from_bmp(d: &[u8]) -> Option<Vec<(f32, f32)>> {
    let layout = BmpLayout::read(d, d.len() as u64)?;
    if !layout.is_bristle() {
        return None;
    }
    bristle_pixels(&layout, &d[layout.off..])
}

pub(super) fn read_bristle_file(path: &std::path::Path) -> Option<Vec<(f32, f32)>> {
    let mut file = std::fs::File::open(path).ok()?;
    let layout = BmpLayout::from_file(&mut file)?;
    if !layout.is_bristle() {
        return None;
    }
    file.seek(SeekFrom::Start(layout.off as u64)).ok()?;
    let mut pixels = vec![0; layout.row * 63];
    file.read_exact(&mut pixels).ok()?;
    bristle_pixels(&layout, &pixels)
}

fn bristle_pixels(layout: &BmpLayout, pixels: &[u8]) -> Option<Vec<(f32, f32)>> {
    let px = layout.bits as usize / 8;
    let mut out = Vec::new();
    for y in 0..63usize {
        let src = if layout.bottom_up { 62 - y } else { y };
        for x in 0..63usize {
            let o = src * layout.row + x * px;
            let c = pixels.get(o..o + 3)?;
            if c.iter().all(|&v| v < 128) && out.len() < 63 {
                out.push(((x as f32 - 31.0) / 31.0, (y as f32 - 31.0) / 31.0));
            }
        }
    }
    (!out.is_empty()).then_some(out)
}
