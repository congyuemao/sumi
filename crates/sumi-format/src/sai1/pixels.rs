//! SAI Ver.1 raster and mask streams as read by SAI 2 in 2024.

use std::collections::hash_map::Entry;

use sumi_core::Layer;
use sumi_core::document::MAX_SIDE;
use sumi_core::linework::ver1::ver1_sample_to_q14;
use sumi_core::selection::Mask;
use sumi_core::tile::{ONE, Px16, TILE, Tile, TileKey, tile_key};

use super::bad;
use crate::{Error, Result};

const BLOCK: usize = 32;
const SAMPLES: usize = BLOCK * BLOCK;
const Q14_ONE: u16 = 0x4000;
const MAX_TILE_BYTES: usize = 512 * 1024 * 1024;
const MAX_MASK_BYTES: usize = 64 * 1024 * 1024;

/// Limits apply to the entire imported document, including sparse masks.
#[derive(Default)]
pub(super) struct PixelBudget {
    tile_bytes: usize,
    mask_bytes: usize,
    decoded_blocks: usize,
}

impl PixelBudget {
    #[cfg(test)]
    pub(super) fn with_one_tile_left() -> Self {
        Self {
            tile_bytes: MAX_TILE_BYTES - TILE * TILE * size_of::<Px16>(),
            ..Self::default()
        }
    }

    pub(super) fn remaining_pixel_tiles(&self) -> usize {
        (MAX_TILE_BYTES - self.tile_bytes) / (TILE * TILE * size_of::<Px16>())
    }

    pub(super) fn tile_limit_error() -> Error {
        Error::Unsupported("SAI Ver.1 pixel and mask tiles exceed the 512 MiB import limit".into())
    }

    fn check_tiles(&self, bytes: usize) -> Result<()> {
        if bytes > MAX_TILE_BYTES - self.tile_bytes {
            return Err(Self::tile_limit_error());
        }
        Ok(())
    }

    pub(super) fn charge_tiles<T>(&mut self, count: usize) -> Result<()> {
        let bytes = count
            .checked_mul(TILE * TILE * size_of::<T>())
            .ok_or_else(Self::tile_limit_error)?;
        self.check_tiles(bytes)?;
        self.tile_bytes += bytes;
        Ok(())
    }
}

fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (head, tail) = data
        .split_at_checked(n)
        .ok_or_else(|| bad("truncated pixel block"))?;
    *data = tail;
    Ok(head)
}

/// In SAI's signed RLE, -128 repeats the next byte 129 times. The plane
/// length locates the next plane even if the final run ends earlier.
fn decode_plane(mut src: &[u8], mut dst: &mut [u8]) -> Result<()> {
    while !dst.is_empty() {
        let control = take(&mut src, 1)?[0] as i8;
        let count = usize::from(control.unsigned_abs()) + 1;
        let (run, tail) = dst
            .split_at_mut_checked(count)
            .ok_or_else(|| bad("pixel RLE run past its 32×32 block"))?;
        if control < 0 {
            run.fill(take(&mut src, 1)?[0]);
        } else {
            run.copy_from_slice(take(&mut src, count)?);
        }
        dst = tail;
    }
    Ok(())
}

/// Returns the number of trailing bytes after the bitmap. The occupancy
/// grid precedes all plane data. In file order, every nonzero grid entry
/// has one u16 byte length and one RLE stream per byte plane.
fn read_blocks<const N: usize>(
    mut data: &[u8],
    [x, y, width, height]: [i32; 4],
    budget: &mut PixelBudget,
    mut write: impl FnMut(TileKey, usize, &[[u16; N]], &mut PixelBudget) -> Result<()>,
) -> Result<usize> {
    // These outer limits cover SAI's drawable bounds for every canvas size.
    // Keeping coordinates in this range also makes all tile offsets fit i32.
    let upper = 100_000 + MAX_SIDE as i32 / 2;
    for (origin, extent) in [(x, width), (y, height)] {
        if origin < -100_000
            || extent < 0
            || origin.checked_add(extent).is_none_or(|end| end > upper)
        {
            return Err(bad("layer pixel rectangle out of coordinate range"));
        }
    }
    let cols = width as usize / BLOCK;
    let rows = height as usize / BLOCK;
    let grid = take(&mut data, cols * rows)?;
    for (i, &occupied) in grid.iter().enumerate() {
        if occupied == 0 {
            continue;
        }
        budget.decoded_blocks += 1;
        if budget.decoded_blocks > 262_144 {
            return Err(Error::Unsupported(
                "SAI Ver.1's used 32×32 pixel blocks exceed the import limit".into(),
            ));
        }
        let mut block = [[0u16; N]; SAMPLES];
        let mut plane = [0u8; SAMPLES];
        // BGRA uses high byte first; a one-channel mask uses low byte first.
        let shifts = if N == 4 { [8, 0] } else { [0, 8] };
        for shift in shifts {
            for channel in 0..N {
                let size = take(&mut data, 2)?;
                let size = usize::from(u16::from_le_bytes([size[0], size[1]]));
                if size > 0x800 {
                    return Err(bad("pixel plane longer than 2048 bytes"));
                }
                decode_plane(take(&mut data, size)?, &mut plane)?;
                for (pixel, byte) in block.iter_mut().zip(&plane) {
                    pixel[channel] |= u16::from(*byte) << shift;
                }
            }
        }

        let x0 = x + ((i % cols) * BLOCK) as i32;
        let y0 = y + ((i / cols) * BLOCK) as i32;
        // Unaligned 32-pixel rows can straddle sumi's 256-pixel tile edge.
        for (dy, row) in block.as_chunks::<BLOCK>().0.iter().enumerate() {
            let mut row = row.as_slice();
            let (mut px, py) = (x0, y0 + dy as i32);
            while !row.is_empty() {
                let ox = px.rem_euclid(TILE as i32) as usize;
                let oy = py.rem_euclid(TILE as i32) as usize;
                let (span, rest) = row.split_at(row.len().min(TILE - ox));
                write(tile_key(px, py), oy * TILE + ox, span, budget)?;
                px += span.len() as i32;
                row = rest;
            }
        }
    }
    Ok(data.len())
}

/// Convert a Ver.1 packed BGRA sample to a stored premultiplied pixel: each
/// channel goes to the Q14 scale SAI 2 imports Ver.1 colour at, colour is
/// capped at alpha, then everything moves to the stored pixel scale.
fn raster_pixel([b, g, r, a]: [u16; 4]) -> Px16 {
    let alpha = ver1_sample_to_q14(a);
    let premultiplied = |v| ver1_sample_to_q14(v).min(alpha);
    [
        q14_to_px16(premultiplied(r)),
        q14_to_px16(premultiplied(g)),
        q14_to_px16(premultiplied(b)),
        q14_to_px16(alpha),
    ]
}

/// Move a 0..=0x4000 (Q14) value to the stored pixel scale, where one is
/// [`ONE`] (0x8000). The scales differ by exactly a factor of two, so no
/// rounding is involved.
fn q14_to_px16(v: u16) -> u16 {
    v * (ONE / Q14_ONE)
}

pub(super) fn read_raster(
    data: &[u8],
    rect: [i32; 4],
    layer: &mut Layer,
    budget: &mut PixelBudget,
) -> Result<usize> {
    read_blocks(
        data,
        rect,
        budget,
        |key, offset, row: &[[u16; 4]], budget| {
            if row.iter().all(|p| p[3] < 4) {
                // alpha quantizes to zero
                return Ok(());
            }
            let tile = match layer.tiles.entry(key) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    budget.charge_tiles::<Px16>(1)?;
                    entry.insert(Tile::transparent())
                }
            };
            for (out, pixel) in tile.raw_mut()[offset..].iter_mut().zip(row) {
                *out = raster_pixel(*pixel);
            }
            Ok(())
        },
    )
}

pub(super) fn read_mask(
    data: &[u8],
    rect: [i32; 4],
    [width, height]: [u32; 2],
    mask: &mut Mask,
    budget: &mut PixelBudget,
) -> Result<usize> {
    // A Ver.1 mask starts black (reveal = 0). Sumi's absent mask tile
    // hides nothing, so inverting Ver.1 reveal requires a finite canvas.
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return Err(bad("invalid mask canvas size"));
    }
    let (w, h) = (width as usize, height as usize);
    let (cols, rows) = (w.div_ceil(TILE), h.div_ceil(TILE));
    let tile_bytes = TILE * TILE * size_of::<f32>();
    let peak_bytes = cols * rows * tile_bytes;
    if peak_bytes > MAX_MASK_BYTES - budget.mask_bytes {
        return Err(Error::Unsupported(
            "SAI Ver.1 masks' hidden default areas exceed the file's 64 MiB mask limit".into(),
        ));
    }
    budget.check_tiles(peak_bytes)?;
    let trailing = read_blocks(data, rect, budget, |key, offset, row: &[[u16; 1]], _| {
        let x = key.0 * TILE as i32 + (offset % TILE) as i32;
        let y = key.1 * TILE as i32 + (offset / TILE) as i32;
        if !(0..w as i32).contains(&x) || !(0..h as i32).contains(&y) {
            return Ok(());
        }
        let row = &row[..row.len().min(w - x as usize)];
        if row.iter().all(|p| p[0] == 0) {
            return Ok(());
        }
        for (out, &[v]) in mask.tile_mut(key)[offset..].iter_mut().zip(row) {
            // Clamp each unsigned mask word to 0x4000, which represents full opacity.
            *out = f32::from(v.min(Q14_ONE)) / f32::from(Q14_ONE);
        }
        Ok(())
    })?;
    for ty in 0..rows {
        let tile_h = (h - ty * TILE).min(TILE);
        for tx in 0..cols {
            let tile_w = (w - tx * TILE).min(TILE);
            let key = (tx as i32, ty as i32);
            for line in mask
                .tile_mut(key)
                .as_chunks_mut::<TILE>()
                .0
                .iter_mut()
                .take(tile_h)
            {
                for coverage in &mut line[..tile_w] {
                    *coverage = 1.0 - *coverage;
                }
            }
        }
    }
    mask.prune();
    let retained_bytes = mask.tiles.len() * tile_bytes;
    budget.tile_bytes += retained_bytes;
    budget.mask_bytes += retained_bytes;
    Ok(trailing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_plane(data: &mut Vec<u8>, value: u8) {
        data.extend_from_slice(&16u16.to_le_bytes());
        for _ in 0..8 {
            data.extend_from_slice(&[0x81, value]); // eight repeats of 128
        }
    }

    #[test]
    fn raster_pixels_cap_colour_at_alpha_on_the_stored_scale() {
        assert_eq!(raster_pixel([0; 4]), [0; 4]);
        assert_eq!(raster_pixel([0xffff; 4]), [ONE; 4]);
        // B 0x7fff, G 0x8000, R 0xffff under alpha 0x8000 (8208 in Q14)
        assert_eq!(
            raster_pixel([0x7fff, 0x8000, 0xffff, 0x8000]),
            [16416, 16416, 16414, 16416]
        );
        // colour without alpha is dropped
        assert_eq!(raster_pixel([0xffff, 0xffff, 0xffff, 3]), [0; 4]);
        assert_eq!(raster_pixel([4, 4, 4, 0xff80]), [2, 2, 2, ONE]);
    }

    #[test]
    fn raster_plane_order_and_sparse_unaligned_tiles() {
        let mut data = vec![0, 7, 0, 0]; // 2x2 grid, only top right occupied
        for byte in [0x20, 0x70, 0xff, 0x80, 0x12, 0x34, 0xff, 0x56] {
            solid_plane(&mut data, byte);
        }
        data.extend_from_slice(&[0xda, 0x7a]); // caller can report the tail
        let mut layer = Layer::new(1, "");
        let unused = read_raster(
            &data,
            [212, -2, 64, 64],
            &mut layer,
            &mut PixelBudget::default(),
        )
        .unwrap();
        assert_eq!(unused, 2);
        // Planes give B 0x2012, G 0x7034, R 0xffff, A 0x8056. On the Q14 scale
        // these are 2056, 7195, 16384 and 8229; red is capped at alpha, then
        // all double onto the stored scale.
        let expected = [16458, 14390, 4112, 16458];
        for (x, y) in [(244, -2), (255, -1), (256, 0), (275, 29)] {
            let key = tile_key(x, y);
            let index =
                y.rem_euclid(TILE as i32) as usize * TILE + x.rem_euclid(TILE as i32) as usize;
            assert_eq!(layer.tiles[&key].raw()[index], expected);
        }
        assert_eq!(layer.tiles.len(), 4);
        assert_eq!(layer.pixel(243, 0), [0.0; 4]);
        assert_eq!(layer.pixel(245, 30), [0.0; 4]);
    }

    #[test]
    fn mask_plane_order_row_order_and_saturation() {
        let mut data = vec![1, 1, 0]; // partial reveal, saturated reveal, missing
        // Eight literal runs. Distinct row values make a transposition visible.
        data.extend_from_slice(&1032u16.to_le_bytes());
        for group in 0..8 {
            data.push(127);
            for i in 0..128 {
                data.push((group * 4 + i / 32) as u8);
            }
        }
        solid_plane(&mut data, 0x20);
        solid_plane(&mut data, 0xff);
        solid_plane(&mut data, 0x7f);
        let mut mask = Mask::new();
        let mut budget = PixelBudget::default();
        read_mask(&data, [0, 0, 96, 32], [99, 33], &mut mask, &mut budget).unwrap();
        assert_eq!(mask.get(0, 0), 0.5);
        assert_eq!(mask.get(2, 17), 1.0 - f32::from(0x2011u16) / 16384.0);
        assert_eq!(mask.get(32, 0), 0.0);
        assert_eq!(mask.get(64, 0), 1.0);
        assert_eq!(mask.get(98, 32), 1.0);
        assert_eq!(mask.get(99, 32), 0.0);
        assert_eq!(budget.tile_bytes, TILE * TILE * size_of::<f32>());

        let mut doc = sumi_core::Document::new(99, 33, None).unwrap();
        let mut layer = Layer::new(5, "masked");
        layer.mask = Some(sumi_core::LayerMask {
            hide: std::sync::Arc::new(mask),
            ..Default::default()
        });
        for x in [0, 32, 64, 98] {
            layer.set_pixel(x, 0, [1.0, 0.0, 0.0, 1.0]);
        }
        doc.layers = vec![layer];
        let rgba = doc.render_rgba8();
        assert_eq!(&rgba[32 * 4..33 * 4], &[255, 0, 0, 255]);
        assert_eq!(rgba[3], 128);
        assert_eq!(rgba[64 * 4 + 3], 0);
        assert_eq!(rgba[98 * 4 + 3], 0);
    }

    #[test]
    fn signed_rle_boundary_truncation_and_overruns() {
        let mut out = [0; 132];
        decode_plane(&[0x80, 7, 2, 4, 5, 6, 0xfe], &mut out).unwrap();
        assert_eq!(&out[..129], &[7; 129]);
        assert_eq!(&out[129..], &[4, 5, 6]);
        assert!(decode_plane(&[0x80], &mut out).is_err());
        assert!(decode_plane(&[0x80, 0], &mut out[..128]).is_err());
        assert!(decode_plane(&[1, 9], &mut out[..2]).is_err());
        assert!(decode_plane(&[1, 9, 8], &mut out[..1]).is_err());
    }

    #[test]
    fn missing_grid_plane_and_large_declarations_fail_before_allocation() {
        let mut mask = Mask::new();
        let mut budget = PixelBudget::default();
        let rect = [0, 0, 32, 32];
        for data in [&[][..], &[1], &[1, 1], &[1, 0, 8], &[1, 1, 8], &[1, 0, 0]] {
            assert!(read_mask(data, rect, [32, 32], &mut mask, &mut budget).is_err());
        }
        for bounds in [
            [0, 0, i32::MAX, i32::MAX],
            [i32::MAX, 0, 32, 32],
            [0, 0, -1, 0],
        ] {
            assert!(read_mask(&[], bounds, [32, 32], &mut mask, &mut budget).is_err());
        }
        assert_eq!(budget.tile_bytes, 0);
        let mut data = vec![1];
        solid_plane(&mut data, 0xff);
        solid_plane(&mut data, 0x3f);
        budget.tile_bytes = 512 * 1024 * 1024;
        assert!(read_mask(&data, rect, [32, 32], &mut mask, &mut budget).is_err());
        assert!(
            read_mask(
                &[0],
                rect,
                [MAX_SIDE, MAX_SIDE],
                &mut mask,
                &mut PixelBudget::default()
            )
            .is_err()
        );
        assert!(mask.tile((0, 0)).is_none());
    }

    #[test]
    fn absent_mask_blocks_cannot_expand_past_remaining_document_budget() {
        let mut budget = PixelBudget {
            mask_bytes: MAX_MASK_BYTES - TILE * TILE * 4,
            ..Default::default()
        };
        let mut mask = Mask::new();
        let err = read_mask(&[0], [0, 0, 32, 32], [257, 1], &mut mask, &mut budget).unwrap_err();
        assert!(err.to_string().contains("64 MiB"));
        assert!(mask.tiles.is_empty());
        assert_eq!(budget.tile_bytes, 0);
    }
}
