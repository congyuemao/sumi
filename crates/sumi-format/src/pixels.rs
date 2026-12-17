//! Pixel data of `.sai2`: layer pixels (`lpix`), the flattened image
//! (`intg`) and layer masks (`mpix`), all compressed with `dpcm`.
//!
//! Ported from GrazySAI (`crates/paint-formats/src/sai2_pixels.rs`, commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9), MIT License, Copyright (c) 2026
//! grazyping; see THIRD-PARTY-NOTICES.md.
//!
//! Layout of an `lpix` block:
//! - the tag `dpcm`, then one u32 per row of 32×32 blocks: the byte length of
//!   that row's data;
//! - a row of blocks is a chain of records, each starting with a two-byte
//!   marker `FF xy`, where `y` is the low four bits of the block's column (a
//!   consistency check) and `x` the record kind:
//!   `0` skip: u16 `n`, then `n + 1` empty blocks;
//!   `5` a block of one color: one pixel (4 × u16);
//!   `A` a 32×32 block with a picture: u16 length (at most 0x3000), then a
//!   bit stream of that length;
//!   `F` end of the row (the column equals the right edge of the area).
//! - a pixel is blue, green, red, alpha; 0x4000 = 1.0; color premultiplied.
//!
//! A picture block stores residuals: each value is predicted from its left,
//! upper and upper-left neighbours and only the correction is written, with a
//! variable-length code. The bit stream is read from the least significant
//! bit. First come the 1024 residuals of the blue channel, then green, red,
//! alpha. One residual:
//! 1. count zero bits up to the first one (`z`, at most 7), skip the one;
//! 2. read one more bit `b`; the code number is `k = 2·z + b`;
//! 3. `k = 0`: the residual is 0;
//! 4. `k = 1..=14`: read `k` bits (`m`) and a sign bit; magnitude `2^k + m − 1`;
//! 5. `k = 15`: a run of zeros: read 7 bits (`n`), then `n + 8` zero residuals.
//!
//! Reconstruction goes row by row, left to right, channels independently, in
//! 16-bit arithmetic. Prediction = left + up − up-left, clamped to
//! 0..=0x4000; neighbours outside the block are zero. Value = prediction +
//! residual. The stored value is clamped to 0..=0x4000 and to at most the
//! pixel's own alpha, while "left" for the next pixel is the value before that
//! clamp.

use std::collections::HashMap;

use crate::{Result, bad};

pub(crate) const BLOCK: i32 = 32;
pub(crate) const BLOCK_LEN: usize = (BLOCK * BLOCK) as usize;
pub(crate) const SAI_ONE: u16 = 0x4000;

/// One file pixel: blue, green, red, alpha; 0..=0x4000, premultiplied.
pub(crate) type SaiPx = [u16; 4];

/// Reads bits from the least significant to the most significant.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    have: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            acc: 0,
            have: 0,
        }
    }

    /// How many bytes of the stream reading has touched so far.
    fn bytes_used(&self) -> usize {
        self.pos - (self.have / 8) as usize
    }

    #[inline]
    fn refill(&mut self) {
        // The longest valid code consumes 9 prefix, 14 magnitude and 1
        // sign bits. Load an entire word only when the next code needs it.
        if self.have >= 24 {
            return;
        }
        let rest = self.data.get(self.pos..).unwrap_or_default();
        let word = if let Some(bytes) = rest.first_chunk::<4>() {
            u32::from_le_bytes(*bytes)
        } else {
            // Preserve the decoder's zero padding and exact bytes_used at EOF.
            let mut bytes = [0; 4];
            bytes[..rest.len()].copy_from_slice(rest);
            u32::from_le_bytes(bytes)
        };
        self.acc |= u64::from(word) << self.have;
        self.pos += 4;
        self.have += 32;
    }

    fn take(&mut self, n: u32) -> u32 {
        let v = (self.acc & ((1u64 << n) - 1)) as u32;
        self.acc >>= n;
        self.have -= n;
        v
    }

    /// The number of zero bits before the first one (which is consumed too).
    fn zeros_then_one(&mut self) -> Option<u32> {
        let z = (self.acc as u32).trailing_zeros();
        if z >= 8 {
            return None; // the format has no such codes
        }
        self.take(z + 1);
        Some(z)
    }
}

/// Decode residuals: `planes` channels one after another, `count` values
/// each. Write channels with a stride of 4 and return the bytes consumed.
fn decode_residuals(data: &[u8], count: usize, planes: usize, out: &mut Vec<i16>) -> Result<usize> {
    out.clear();
    out.resize(count * 4, 0);
    let mut bits = Bits::new(data);
    for channel in 0..planes {
        let mut i = 0;
        while i < count {
            bits.refill();
            let zeros = bits
                .zeros_then_one()
                .ok_or_else(|| bad("broken code in a pixel block"))?;
            let code = zeros * 2 + bits.take(1);
            match code {
                0 => i += 1,
                1..=14 => {
                    let low = bits.take(code);
                    let negative = bits.take(1) == 1;
                    let magnitude = ((1u32 << code) + low - 1) as i32;
                    out[i * 4 + channel] = (if negative { -magnitude } else { magnitude }) as i16;
                    i += 1;
                }
                _ => i += (bits.take(7) + 8) as usize, // a run of zeros
            }
        }
    }
    Ok(bits.bytes_used())
}

/// Rebuild a block's pixels from its residuals in BGRA, 0..=0x4000.
fn reconstruct(residuals: &[i16], out: &mut Vec<SaiPx>) {
    let b = BLOCK as usize;
    out.resize(BLOCK_LEN, [0; 4]);
    for y in 0..b {
        let mut left = [0u16; 4]; // the value on the left before clamping
        let mut up_left = [0u16; 4];
        for x in 0..b {
            let up = if y == 0 {
                [0u16; 4]
            } else {
                out[(y - 1) * b + x]
            };
            let res = &residuals[(y * b + x) * 4..][..4];
            let value: [u16; 4] = std::array::from_fn(|c| {
                let predicted = left[c]
                    .wrapping_add(up[c])
                    .saturating_sub(up_left[c])
                    .min(SAI_ONE);
                predicted.wrapping_add(res[c] as u16)
            });
            let alpha = value[3] as i16;
            out[y * b + x] = value.map(|v| (v as i16).min(alpha).clamp(0, SAI_ONE as i16) as u16);
            left = value;
            up_left = up;
        }
    }
}

/// Keep a solid record as one pixel until it reaches the destination tile.
#[derive(Clone, Copy)]
pub(crate) enum PixelBlock<'a> {
    Solid(SaiPx),
    Pixels(&'a [SaiPx]),
}

impl PixelBlock<'_> {
    pub(crate) fn is_empty(self) -> bool {
        match self {
            Self::Solid(p) => p == [0; 4],
            Self::Pixels(px) => px.iter().all(|p| *p == [0; 4]),
        }
    }
}

fn u16_at(d: &[u8], o: usize) -> Result<u16> {
    let s = d
        .get(o..o + 2)
        .ok_or_else(|| bad("layer data is cut short"))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

/// Decode a whole `lpix` block over `rect` (32 px blocks: left, top, width,
/// height). The callback receives each solid or decoded 32×32 BGRA record.
/// Skipped blocks are transparent.
pub(crate) fn decode_lpix(
    data: &[u8],
    rect: [i32; 4],
    mut put: impl FnMut(i32, i32, PixelBlock<'_>),
) -> Result<()> {
    let [left, top, width, height] = rect;
    if width <= 0 || height <= 0 {
        return Ok(());
    }
    if data.get(0..4) != Some(b"dpcm") {
        return Err(bad("a layer uses an unknown compression"));
    }
    if !(-8192..=8192).contains(&left)
        || !(-8192..=8192).contains(&top)
        || width > 8192
        || height > 8192
    {
        return Err(bad("a layer's bounds are implausible"));
    }
    let (right, bottom) = (left + width, top + height);
    let rows = (bottom - top) as usize;
    let mut o = 4 + rows * 4;
    let mut pixels = Vec::new();
    let mut residuals = Vec::new();
    for by in top..bottom {
        let mut bx = left;
        loop {
            let marker = data
                .get(o..o + 2)
                .ok_or_else(|| bad("layer data is cut short"))?;
            if marker[0] != 0xFF || i32::from(marker[1] & 0x0F) != bx & 0x0F {
                return Err(bad(format!(
                    "layer data is out of step in block row {by}, block {bx}"
                )));
            }
            o += 2;
            match marker[1] >> 4 {
                0xF if bx == right => break,
                0x0 if bx < right => {
                    bx += i32::from(u16_at(data, o)?) + 1;
                    o += 2;
                }
                0x5 if bx < right => {
                    let raw = data
                        .get(o..o + 8)
                        .ok_or_else(|| bad("layer data is cut short"))?;
                    o += 8;
                    let px: SaiPx = std::array::from_fn(|c| {
                        u16::from_le_bytes([raw[c * 2], raw[c * 2 + 1]]).min(SAI_ONE)
                    });
                    if px != [0; 4] {
                        put(bx, by, PixelBlock::Solid(px));
                    }
                    bx += 1;
                }
                0xA if bx < right => {
                    let len = u16_at(data, o)? as usize;
                    o += 2;
                    if len > 0x3000 {
                        return Err(bad("a pixel block is too large"));
                    }
                    let body = data
                        .get(o..o + len)
                        .ok_or_else(|| bad("layer data is cut short"))?;
                    o += len;
                    decode_residuals(body, BLOCK_LEN, 4, &mut residuals)?;
                    reconstruct(&residuals, &mut pixels);
                    put(bx, by, PixelBlock::Pixels(&pixels));
                    bx += 1;
                }
                _ => {
                    return Err(bad(format!("unknown record in block row {by}, block {bx}")));
                }
            }
        }
    }
    Ok(())
}

/// The flattened image from an `intg` block: RGBA8, rows top to bottom.
///
/// The picture is split into 256×256 blocks. After the tag `dpcm` comes one
/// u32 per block (its byte length including the marker), then the blocks row
/// by row: the marker `FF` and the block's column, then every pixel row as a
/// separate bit stream (the same codes as layers), byte aligned; each row of
/// blocks ends with a marker carrying the number of blocks. A pixel is blue,
/// green, red, alpha, 8 bits each; prediction left + up − up-left within the
/// block.
///
/// The number of channels is not stored next to the data: SAI derives it from
/// the header's background byte (4 with a transparent background, 3 with an
/// opaque one). This reads with exactly `planes` channels, as SAI does.
pub(crate) fn decode_intg_planes(
    data: &[u8],
    width: u32,
    height: u32,
    planes: usize,
) -> Result<Vec<u8>> {
    if data.get(0..4) != Some(b"dpcm") {
        return Err(bad("the flattened image uses an unknown compression"));
    }
    let (w, h) = (width as usize, height as usize);
    let start = 4 + w.div_ceil(256) * h.div_ceil(256) * 4;
    decode_intg_with(data, start, w, h, planes)
}

/// Like [`decode_intg_planes`], trying `planes` channels first and then the
/// other count (3 or 4).
pub(crate) fn decode_intg(data: &[u8], width: u32, height: u32, planes: usize) -> Result<Vec<u8>> {
    let other = if planes == 3 { 4 } else { 3 };
    decode_intg_planes(data, width, height, planes)
        .or_else(|_| decode_intg_planes(data, width, height, other))
}

fn decode_intg_with(
    data: &[u8],
    start: usize,
    w: usize,
    h: usize,
    planes: usize,
) -> Result<Vec<u8>> {
    // at most 2^29 pixels (2 GB) in one piece
    if w * h > 1 << 29 {
        return Err(bad("the flattened image is too large to read in one piece"));
    }
    let (bw, bh) = (w.div_ceil(256), h.div_ceil(256));
    // every 256×256 block has at least its plane codes, otherwise the size is false
    if bw * bh * planes * 2 > data.len() {
        return Err(bad("the flattened image is shorter than its size"));
    }
    // sumi addition: every pixel row of every block is its own byte-aligned
    // stream of at least one byte, so a smaller block cannot describe a
    // picture this large (keeps a tiny file from allocating gigabytes)
    if start + h * bw > data.len() {
        return Err(bad("the flattened image is shorter than its size"));
    }
    let mut img = vec![0u8; w * h * 4];
    let mut res = Vec::new();
    let mut o = start;
    let marker = |o: usize, n: usize| -> Result<()> {
        match data.get(o..o + 2) {
            Some(m) if m[0] == 0xFF && m[1] as usize == n & 0xFF => Ok(()),
            _ => Err(bad("the flattened image is out of step")),
        }
    };
    for by in 0..bh {
        let rows = (h - by * 256).min(256);
        for bx in 0..bw {
            marker(o, bx)?;
            o += 2;
            let cols = (w - bx * 256).min(256);
            let mut above = vec![[0i16; 4]; cols];
            for y in 0..rows {
                let rest = data
                    .get(o..)
                    .ok_or_else(|| bad("the flattened image is cut short"))?;
                o += decode_residuals(rest, cols, planes, &mut res)?;
                let mut left = [0i16; 4];
                let mut up_left = [0i16; 4];
                let row = (by * 256 + y) * w + bx * 256;
                for (x, cell) in above.iter_mut().enumerate() {
                    let up = *cell;
                    for c in 0..4 {
                        let predicted = (left[c] as u16)
                            .wrapping_add(up[c] as u16)
                            .saturating_sub(up_left[c] as u16)
                            .min(255);
                        left[c] = (predicted as i16).wrapping_add(res[x * 4 + c]);
                        cell[c] = left[c].clamp(0, 255);
                    }
                    up_left = up;
                    let p = *cell;
                    let alpha = if planes == 4 { p[3] as u8 } else { 255 };
                    img[(row + x) * 4..(row + x) * 4 + 4]
                        .copy_from_slice(&[p[2] as u8, p[1] as u8, p[0] as u8, alpha]);
                }
            }
        }
        marker(o, bw)?;
        o += 2;
    }
    Ok(img)
}

/// A decoded 32×32 mask block. Values are how much of the layer is hidden:
/// 0 = visible, 0x4000 = fully hidden.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MaskBlock {
    /// Every value the same (kept compact: a uniform block costs 4 bytes in
    /// the file, so expanding it eagerly would let a small file use a lot of
    /// memory).
    Uniform(u16),
    Values(Vec<u16>),
}

impl MaskBlock {
    pub fn get(&self, i: usize) -> u16 {
        match self {
            MaskBlock::Uniform(v) => *v,
            MaskBlock::Values(v) => v[i],
        }
    }
}

/// Rebuild one channel of a mask block from its residuals (the same
/// prediction as pixels).
fn reconstruct_mask(residuals: &[i16]) -> Vec<u16> {
    let b = BLOCK as usize;
    let mut out = vec![0u16; BLOCK_LEN];
    for y in 0..b {
        let (mut left, mut up_left) = (0u16, 0u16);
        for x in 0..b {
            let up = if y == 0 { 0 } else { out[(y - 1) * b + x] };
            let predicted = left.wrapping_add(up).saturating_sub(up_left).min(SAI_ONE);
            let value = predicted.wrapping_add(residuals[(y * b + x) * 4] as u16);
            out[y * b + x] = (value as i16).clamp(0, SAI_ONE as i16) as u16;
            left = value;
            up_left = up;
        }
    }
    out
}

/// Decode a mask block `mpix` over `rect` (32 px blocks: left, top, width,
/// height). Returns the non-empty blocks for which `keep(bx, by)` is true;
/// missing blocks are zero (nothing hidden).
pub(crate) fn decode_mpix(
    data: &[u8],
    rect: [i32; 4],
    keep: impl Fn(i32, i32) -> bool,
) -> Result<HashMap<(i32, i32), MaskBlock>> {
    let [left, top, width, height] = rect;
    let mut out = HashMap::new();
    if width <= 0 || height <= 0 {
        return Ok(out);
    }
    if data.get(0..4) != Some(b"dpcm") {
        return Err(bad("a mask uses an unknown compression"));
    }
    if !(-8192..=8192).contains(&left)
        || !(-8192..=8192).contains(&top)
        || width > 8192
        || height > 8192
    {
        return Err(bad("a mask's bounds are implausible"));
    }
    let right = left + width;
    let mut o = 4 + height as usize * 4;
    let mut residuals = Vec::new();
    for by in top..top + height {
        let mut bx = left;
        loop {
            let marker = data
                .get(o..o + 2)
                .ok_or_else(|| bad("mask data is cut short"))?;
            if marker[0] != 0xFF || i32::from(marker[1] & 0x0F) != bx & 0x0F {
                return Err(bad(format!(
                    "mask data is out of step in block row {by}, block {bx}"
                )));
            }
            o += 2;
            match marker[1] >> 4 {
                0xF if bx == right => break,
                0x0 if bx < right => {
                    bx += i32::from(u16_at(data, o)?) + 1;
                    o += 2;
                }
                0x5 if bx < right => {
                    let v = u16_at(data, o)?.min(SAI_ONE);
                    o += 2;
                    if v != 0 && keep(bx, by) {
                        out.insert((bx, by), MaskBlock::Uniform(v));
                    }
                    bx += 1;
                }
                0xA if bx < right => {
                    let len = u16_at(data, o)? as usize;
                    o += 2;
                    let body = data
                        .get(o..o + len)
                        .ok_or_else(|| bad("mask data is cut short"))?;
                    o += len;
                    decode_residuals(body, BLOCK_LEN, 1, &mut residuals)?;
                    let values = reconstruct_mask(&residuals);
                    if keep(bx, by) {
                        out.insert((bx, by), MaskBlock::Values(values));
                    }
                    bx += 1;
                }
                k => {
                    return Err(bad(format!(
                        "unknown mask record {k:X} in block row {by}, block {bx}"
                    )));
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write::{BitWriter, encode_plane};

    #[test]
    fn codes_match_bit_by_bit_and_consume_only_the_current_row() {
        let mut values: Vec<i32> = (-16384..=16384).collect();
        for n in [1, 2, 7, 8, 9, 134, 135, 136, 142, 143, 270, 1024] {
            values.push(-31);
            values.extend(std::iter::repeat_n(0, n));
        }
        let mut bits = Vec::new();
        let mut emit = |value: u32, n: u32| {
            bits.extend((0..n).map(|i| ((value >> i) & 1) as u8));
        };
        let mut pos = 0;
        while pos < values.len() {
            let v = values[pos];
            let run = values[pos..]
                .iter()
                .take(135)
                .take_while(|&&d| d == 0)
                .count();
            let k = if run >= 8 {
                15
            } else {
                (v.unsigned_abs() + 1).ilog2()
            };
            emit(0, k / 2);
            emit(1, 1);
            emit(k & 1, 1);
            if run >= 8 {
                emit(run as u32 - 8, 7);
                pos += run;
            } else {
                if v != 0 {
                    emit(v.unsigned_abs() + 1, k);
                    emit(u32::from(v < 0), 1);
                }
                pos += 1;
            }
        }
        let expected: Vec<u8> = bits
            .chunks(8)
            .map(|chunk| chunk.iter().rev().fold(0, |v, bit| (v << 1) | bit))
            .collect();
        let mut buf = vec![0xFF, 0xA2];
        let mut writer = BitWriter::new(&mut buf);
        encode_plane(&mut writer, values.iter().copied());
        writer.finish();
        assert_eq!(buf[2..], expected);
        let mut out = vec![123; values.len() * 4];
        for tail in [0, 1, 2, 3, 8] {
            buf.resize(2 + expected.len() + tail, 0xff);
            let used = decode_residuals(&buf[2..], values.len(), 1, &mut out).unwrap();
            assert_eq!(used, expected.len());
            for (px, &v) in out.as_chunks::<4>().0.iter().zip(&values) {
                assert_eq!(*px, [v as i16, 0, 0, 0]);
            }
        }
    }
}
