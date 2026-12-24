//! Pixel tiles.
//!
//! Layers store their pixels as premultiplied RGBA in 16-bit integer
//! channels, full scale [`ONE`] = 32768 (SAI's and GrazySAI's 15-bit grid;
//! `.sai2` files use half that, 0x4000). That is 8 bytes a pixel, half of
//! what `f32` channels took. Code that computes with pixels works in
//! [`Px`] (premultiplied `f32`, 0..=1) and converts at the tile boundary:
//! [`Tile::get`] / [`Tile::set`] for single pixels, [`Tile::to_f32`] /
//! [`Tile::from_f32`] / [`Tile::store`] for whole tiles, [`Tile::raw`] /
//! [`Tile::raw_mut`] for the stored integers.
//!
//! A tile's pixels are shared copy-on-write (`Arc`): cloning a tile, a
//! layer or a whole document copies no pixels until one side changes them.
//! That is what makes background saving and recovery snapshots cheap. Code
//! that changes many pixels takes [`Tile::raw_mut`] once instead of calling
//! [`Tile::put`] per pixel (each call checks the sharing).

use std::sync::Arc;

/// Edge length of a square tile, in pixels (the same tile size `.sai2` uses).
pub const TILE: usize = 256;
pub const TILE_I32: i32 = TILE as i32;

/// Full scale of a stored channel (1.0).
pub const ONE: u16 = 1 << 15;

/// Premultiplied RGBA, each channel in 0..=1.
pub type Px = [f32; 4];

/// A stored pixel: premultiplied RGBA, each channel in 0..=[`ONE`], color
/// channels never above alpha.
pub type Px16 = [u16; 4];

pub const TRANSPARENT: Px = [0.0; 4];

/// Tile coordinates: which 256×256 block a pixel falls in.
pub type TileKey = (i32, i32);

pub fn tile_key(x: i32, y: i32) -> TileKey {
    (x.div_euclid(TILE_I32), y.div_euclid(TILE_I32))
}

const SCALE: f32 = ONE as f32;
const INV: f32 = 1.0 / ONE as f32;

/// A working pixel rounded to the stored grid (clamped to 0..=1, color
/// channels limited to alpha so the pixel stays a valid premultiplied one).
#[inline]
pub fn quantize(p: Px) -> Px16 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * SCALE + 0.5) as u16;
    let a = q(p[3]);
    [q(p[0]).min(a), q(p[1]).min(a), q(p[2]).min(a), a]
}

/// A stored pixel as a working one.
#[inline]
pub fn expand(p: Px16) -> Px {
    p.map(|v| v as f32 * INV)
}

/// A working pixel after a round trip through storage.
#[inline]
pub fn round_trip(p: Px) -> Px {
    expand(quantize(p))
}

/// SAI's "preserve opacity" (锁定透明像素): `new` painted over `old`
/// keeps `old`'s alpha. Its color is `new`'s (straight) color, or `old`'s
/// where `new` has no alpha (an eraser changes nothing).
#[inline]
pub fn keep_alpha(old: Px, new: Px) -> Px {
    let a = old[3];
    if a <= 0.0 || new[3] <= 0.0 {
        return old;
    }
    let k = a / new[3];
    [new[0] * k, new[1] * k, new[2] * k, a]
}

/// A 256×256 block of premultiplied pixels.
#[derive(Clone)]
pub struct Tile {
    px: Arc<[Px16]>,
}

impl PartialEq for Tile {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.px, &other.px) || self.px == other.px
    }
}

impl Tile {
    pub fn transparent() -> Self {
        Tile {
            // Collect a known-length iterator straight into the shared slice.
            // A temporary Vec would copy another 512 KiB per new tile.
            px: std::iter::repeat_n([0; 4], TILE * TILE).collect(),
        }
    }

    /// Dense even when every pixel is the same: a compact one-colour form
    /// would make every `raw`/`raw_mut` caller (about 90) handle it, and such
    /// tiles are rare on layers (the paper colour is a document setting).
    pub fn filled(p: Px) -> Self {
        Tile {
            px: std::iter::repeat_n(quantize(p), TILE * TILE).collect(),
        }
    }

    /// Whether two tiles share their pixels (a clone not changed since).
    pub fn shares_pixels(&self, other: &Tile) -> bool {
        Arc::ptr_eq(&self.px, &other.px)
    }

    /// An identity of the pixel buffer: changes when the tile's pixels are
    /// replaced or copied on write (for caches such as layer thumbnails,
    /// which must not hold clones that would force copies).
    pub fn pixels_id(&self) -> usize {
        Arc::as_ptr(&self.px) as *const Px16 as usize
    }

    /// A tile from `TILE × TILE` row-major working pixels.
    pub fn from_f32(px: &[Px]) -> Self {
        assert_eq!(px.len(), TILE * TILE, "a tile has TILE × TILE pixels");
        Tile {
            px: px.iter().map(|&p| quantize(p)).collect(),
        }
    }

    /// A tile from `TILE × TILE` row-major stored pixels.
    pub fn from_raw(px: Box<[Px16]>) -> Self {
        assert_eq!(px.len(), TILE * TILE, "a tile has TILE × TILE pixels");
        Tile { px: px.into() }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> Px {
        expand(self.px[y * TILE + x])
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, p: Px) {
        self.raw_mut()[y * TILE + x] = quantize(p);
    }

    /// The pixel at row-major index `i`.
    #[inline]
    pub fn at(&self, i: usize) -> Px {
        expand(self.px[i])
    }

    /// Set the pixel at row-major index `i`.
    #[inline]
    pub fn put(&mut self, i: usize, p: Px) {
        self.raw_mut()[i] = quantize(p);
    }

    /// All pixels as working pixels, row-major.
    pub fn to_f32(&self) -> Vec<Px> {
        self.px.iter().map(|&p| expand(p)).collect()
    }

    /// Replace all pixels with `TILE × TILE` row-major working pixels.
    pub fn store(&mut self, px: &[Px]) {
        assert_eq!(px.len(), TILE * TILE, "a tile has TILE × TILE pixels");
        for (d, &s) in self.raw_mut().iter_mut().zip(px) {
            *d = quantize(s);
        }
    }

    /// Change every pixel: `f(index, pixel)` returns the new pixel, or
    /// `None` to leave it as it is.
    pub fn update(&mut self, mut f: impl FnMut(usize, Px) -> Option<Px>) {
        for (i, d) in self.raw_mut().iter_mut().enumerate() {
            if let Some(p) = f(i, expand(*d)) {
                *d = quantize(p);
            }
        }
    }

    /// The stored pixels, row-major.
    pub fn raw(&self) -> &[Px16] {
        &self.px
    }

    /// The stored pixels, row-major, mutable. Callers keep them valid:
    /// channels at most [`ONE`], color at most alpha.
    pub fn raw_mut(&mut self) -> &mut [Px16] {
        Arc::make_mut(&mut self.px)
    }

    /// The nonempty result of expanding and re-quantizing a stored tile.
    /// Every valid u16 component divided by 2^15 is exact in f32. Raw
    /// imports can also contain hidden RGB or values above full scale, so
    /// check that the round trip is an identity before sharing the pixels.
    pub(crate) fn normalized(&self) -> Option<Self> {
        if self.is_empty() {
            return None;
        }
        if self
            .raw()
            .iter()
            .all(|&[r, g, b, a]| a <= ONE && r.max(g).max(b) <= a)
        {
            return Some(self.clone());
        }
        Some(Self {
            px: self.raw().iter().map(|&p| quantize(expand(p))).collect(),
        })
    }

    /// True when every pixel is fully transparent, so the tile can be dropped.
    pub fn is_empty(&self) -> bool {
        self.px.iter().all(|p| p[3] == 0)
    }
}

impl std::fmt::Debug for Tile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tile")
            .field("empty", &self.is_empty())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_handle_negative_coordinates() {
        assert_eq!(tile_key(0, 0), (0, 0));
        assert_eq!(tile_key(255, 256), (0, 1));
        assert_eq!(tile_key(-1, -256), (-1, -1));
        assert_eq!(tile_key(-257, 0), (-2, 0));
    }

    #[test]
    fn storage_rounds_to_the_15_bit_grid() {
        let mut t = Tile::transparent();
        t.set(3, 4, [0.25, 0.5, 0.75, 1.0]);
        assert_eq!(t.get(3, 4), [0.25, 0.5, 0.75, 1.0]);
        assert_eq!(t.raw()[4 * TILE + 3], [8192, 16384, 24576, 32768]);
        // out of range values are clamped, color never above alpha
        t.put(0, [2.0, -1.0, 0.6, 0.5]);
        assert_eq!(t.raw()[0], [16384, 0, 16384, 16384]);
        // one step is 1/32768
        let p = round_trip([0.0, 0.0, 0.0, 0.123_456]);
        assert!((p[3] - 0.123_456).abs() <= 0.5 / 32768.0);
        assert!(Tile::filled([0.0; 4]).is_empty());
        // clones share pixels until one is changed
        let a = Tile::filled([0.5; 4]);
        let mut b = a.clone();
        assert!(a.shares_pixels(&b) && a == b);
        b.put(0, [0.0; 4]);
        assert!(!a.shares_pixels(&b) && a != b);
        assert_eq!(a.get(0, 0), [0.5; 4]);
        assert!(!Tile::filled([0.0, 0.0, 0.0, 1.0 / 32768.0]).is_empty());
    }
}
