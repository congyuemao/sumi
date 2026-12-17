//! SAI's brush 形状 (blotmap shape) and 纹理 (brush texture) for one
//! stroke: both are gray textures fixed to the canvas (not to the dab) that
//! change each dab's edge coverage before it is laid.
//!
//! Ported from GrazySAI (`crates/paint-core/src/stroke.rs`: `Grain`,
//! `DabGrain`, the `BLOT_*` tables, `grain_tiles`, `dab_grain`; commit
//! 0dece6f, MIT License, Copyright (c) 2026 grazyping); see
//! THIRD-PARTY-NOTICES.md and GrazySAI `docs/29-brush-form-texture.md`:
//!
//! - blotmap: `coverage = edge · B − t · A − C`, clamped to 0..=1, with
//!   B, C, D from tables by hardness step and `A = B · D · strength / 255`;
//! - texture: from the edge coverage in 1/16384 subtract
//!   `(0x4000 − ((t·257/2 + 1)/2)) · s / 256` with saturation, where `s` is
//!   the strength in 1/256 (optionally scaled by "Affect by MinDens").
//!
//! A brush texture without a name uses the layer's paper texture, whose
//! values are used inverted (every 4 bytes as one negated 32-bit number).

use std::collections::HashMap;
use std::sync::Arc;

use crate::brush::{BrushParams, HARDNESS_STEPS};
use crate::layer::Layer;
use crate::texture::{self, Kind, Texture};
use crate::tile::{TILE, TILE_I32, TileKey};

/// Blot threshold coefficients by hardness step 0..=4 (SAI's tables).
const BLOT_B: [f64; 5] = [1.263157894736842, 2.0, 2.5714285714285716, 4.0, 6.0];
const BLOT_C: [f64; 5] = [
    0.15789473684210525,
    0.2727272727272727,
    0.42857142857142855,
    0.5,
    0.5,
];
const BLOT_D: [f64; 5] = [
    0.6666666666666666,
    0.7272727272727273,
    0.8888888888888888,
    1.0,
    1.3333333333333333,
];

/// The hardness step nearest to `h` (0 = softest).
fn hardness_index(h: f32) -> usize {
    let mut best = 0;
    for (i, v) in HARDNESS_STEPS.iter().enumerate() {
        if (h - v).abs() < (h - HARDNESS_STEPS[best]).abs() {
            best = i;
        }
    }
    best
}

/// The shape and texture of a stroke, with the texture values sampled so
/// far (per canvas tile).
pub(crate) struct Grain {
    blot: Option<(Arc<Texture>, f32, u16)>,
    texture: Option<(Arc<Texture>, f32, u16)>,
    /// The texture is the layer's paper: values read inverted.
    paper: bool,
    by_min_density: bool,
    inverted: [bool; 2],
    cache: [HashMap<TileKey, Arc<[u8]>>; 2],
}

impl Grain {
    // In-memory assets for stroke equivalence tests. Exercise the regular tile sampler
    // (including paper polarity) without sharing a filesystem asset root across tests.
    #[cfg(test)]
    pub(crate) fn test_pattern(blot: f32, texture: f32, paper: bool) -> Option<Self> {
        if blot == 0.0 && texture == 0.0 {
            return None;
        }
        let pattern = Arc::new(Texture {
            width: 8,
            height: 8,
            gray: (0..64).map(|i| (i * 73) as u8).collect(),
        });
        Some(Self {
            blot: (blot > 0.0).then(|| (pattern.clone(), blot, 73)),
            texture: (texture > 0.0).then_some((pattern, texture, 125)),
            paper,
            by_min_density: true,
            inverted: [false; 2],
            cache: Default::default(),
        })
    }

    /// The brush's shape and texture, or `None` when it has neither (or
    /// none of its assets can be found — then it paints as a plain circle).
    pub(crate) fn new(brush: &BrushParams, layer: &Layer) -> Option<Self> {
        let blot = brush.shape.as_ref().and_then(|s| {
            (s.strength > 0.0)
                .then(|| texture::texture(Kind::Blot, &s.name))
                .flatten()
                .map(|t| (t, s.strength, s.scale))
        });
        let (tex, paper, by_min_density) = match &brush.texture {
            Some(t) if t.strength > 0.0 => {
                let found = match &t.name {
                    Some(name) => texture::texture(Kind::BrushTexture, name).map(|x| (x, false)),
                    None => layer
                        .props
                        .paper
                        .as_ref()
                        .and_then(|p| texture::texture(Kind::Paper, &p.name))
                        .map(|x| (x, true)),
                };
                match found {
                    Some((x, paper)) => (Some((x, t.strength, t.scale)), paper, t.by_min_density),
                    None => (None, false, false),
                }
            }
            _ => (None, false, false),
        };
        if blot.is_none() && tex.is_none() {
            return None;
        }
        Some(Grain {
            blot,
            texture: tex,
            paper,
            by_min_density,
            // Sumi: combine the two user inversions after resolving paper polarity.
            inverted: [
                brush.details.invert_blot
                    ^ (brush.erases() && brush.details.invert_blot_transparent),
                brush.details.invert_texture
                    ^ (brush.erases() && brush.details.invert_texture_transparent),
            ],
            cache: Default::default(),
        })
    }

    /// Texture `which` (0 blot, 1 texture) over the tiles of a rectangle.
    fn tiles(&mut self, which: usize, x0: i32, y0: i32, x1: i32, y1: i32) -> Option<GrainTiles> {
        let (tex, _, scale) = if which == 0 {
            self.blot.as_ref()?
        } else {
            self.texture.as_ref()?
        };
        let invert = which == 1 && self.paper;
        // A native 256px repeat is already one aligned sample tile. All
        // canvas tiles, including negative ones, use the same phase. Share
        // the result within the stroke, after applying either inversion.
        let aligned = *scale == 100 && tex.width == TILE && tex.height == TILE;
        let (tx0, ty0) = (x0.div_euclid(TILE_I32), y0.div_euclid(TILE_I32));
        let (tx1, ty1) = (x1.div_euclid(TILE_I32), y1.div_euclid(TILE_I32));
        let mut tiles = Vec::new();
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let key = if aligned { (0, 0) } else { (tx, ty) };
                let t = self.cache[which].entry(key).or_insert_with(|| {
                    let mut v = if aligned {
                        tex.gray.clone()
                    } else {
                        texture::sample(tex, *scale, tx * TILE_I32, ty * TILE_I32, TILE, TILE)
                    };
                    if invert {
                        // SAI reads the layer paper as negated 32-bit words
                        for c in v.as_chunks_mut::<4>().0 {
                            *c = u32::from_le_bytes(*c).wrapping_neg().to_le_bytes();
                        }
                    }
                    if self.inverted[which] {
                        for value in &mut v {
                            *value = 255 - *value;
                        }
                    }
                    v.into()
                });
                tiles.push(Arc::clone(t));
            }
        }
        Some(GrainTiles {
            tx0,
            ty0,
            nx: tx1 - tx0 + 1,
            tiles,
        })
    }

    /// The shape and texture for one dab at (`x`, `y`) reaching `reach`
    /// pixels, drawn with `diameter` at `pressure`.
    pub(crate) fn dab(
        &mut self,
        brush: &BrushParams,
        x: f32,
        y: f32,
        pressure: f32,
        diameter: f32,
        reach: f32,
    ) -> Option<DabGrain> {
        let (x0, x1) = ((x - reach).floor() as i32, (x + reach).ceil() as i32);
        let (y0, y1) = ((y - reach).floor() as i32, (y + reach).ceil() as i32);
        // The soft kernel also reads the blot one pixel past the dab.
        let soft = brush.details.sharp_blot == Some(false);
        let pad = i32::from(soft);
        let blot = match self.blot.as_ref().map(|b| b.1) {
            Some(strength) => {
                let h = hardness_index(brush.hardness);
                let (b, c) = (BLOT_B[h], BLOT_C[h]);
                let a = b * BLOT_D[h] * f64::from(strength) / 255.0;
                Some((
                    self.tiles(0, x0 - pad, y0 - pad, x1 + pad, y1 + pad)?,
                    [a as f32, b as f32, c as f32],
                ))
            }
            None => None,
        };
        let tex = match self.texture.as_ref().map(|t| t.1) {
            Some(strength) => {
                let mut s = f64::from(strength);
                if self.by_min_density {
                    let p = if brush.density_by_pressure {
                        pressure.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let q = 1.0 - f64::from(p);
                    s *= (f64::from(brush.min_density) * 32.0 * q * q + 1.0)
                        * f64::from(diameter).clamp(1.0, 5.0)
                        * 0.2;
                }
                // After sumi's grain modulation, add (1-pressure)*texscr*(min_density+2)
                // to the texture strength, as in SAI 2.
                s += f64::from((1.0 - pressure.clamp(0.0, 1.0)) * brush.details.scratch_pressure)
                    * (2.0 + f64::from(brush.min_density));
                Some((self.tiles(1, x0, y0, x1, y1)?, texture_strength_8_8(s)))
            }
            None => None,
        };
        Some(DabGrain { blot, tex, soft })
    }
}

/// The texture strength as an unsigned 16-bit 8.8 fixed-point number
/// (256 = 1).
///
/// Strengths above 255 are clamped to 255 (NaN also becomes 255, as
/// `f64::min` returns the other operand). The fraction is truncated toward
/// zero. The result keeps only the low 16 bits, so a negative strength wraps
/// around modulo 2^16 instead of clamping to zero: -1/256 becomes 0xffff and
/// -1 becomes 0xff00. Strengths so negative that the fixed-point value leaves
/// the i64 range saturate there, which wraps to 0.
fn texture_strength_8_8(s: f64) -> u32 {
    let fixed = (s.min(255.0) * 256.0) as i64;
    fixed.rem_euclid(1 << 16) as u32
}

/// Texture values on the tiles one dab touches.
pub(crate) struct GrainTiles {
    tx0: i32,
    ty0: i32,
    nx: i32,
    tiles: Vec<Arc<[u8]>>,
}

impl GrainTiles {
    fn at(&self, x: i32, y: i32) -> u32 {
        let (tx, ty) = (
            x.div_euclid(TILE_I32) - self.tx0,
            y.div_euclid(TILE_I32) - self.ty0,
        );
        let t = &self.tiles[(ty * self.nx + tx) as usize];
        u32::from(t[(y.rem_euclid(TILE_I32) * TILE_I32 + x.rem_euclid(TILE_I32)) as usize])
    }
}

/// The shape and texture of one dab.
pub(crate) struct DabGrain {
    /// Blot: values and `coverage = edge·B − t·A − C`.
    blot: Option<(GrainTiles, [f32; 3])>,
    /// Texture: values and strength in 1/256.
    tex: Option<(GrainTiles, u32)>,
    /// With SAI 2's soft blot (清晰洇染 off), use `stroke::soft_blot`.
    /// With the sharp blot, evaluate each pixel from the exact dab centre.
    soft: bool,
}

impl DabGrain {
    /// The coverage of pixel (`x`, `y`) given the dab's edge coverage `cov`.
    pub(crate) fn apply(&self, cov: f32, x: i32, y: i32) -> f32 {
        self.apply_texture(self.apply_blot(cov, x, y), x, y)
    }

    /// A blot over a texture of one gray `value`, coefficients `[A, B, C]`.
    #[cfg(test)]
    pub(crate) fn flat_blot(value: u8, abc: [f32; 3], soft: bool) -> DabGrain {
        let tiles = GrainTiles {
            tx0: -1,
            ty0: -1,
            nx: 3,
            tiles: (0..9).map(|_| vec![value; TILE * TILE].into()).collect(),
        };
        DabGrain {
            blot: Some((tiles, abc)),
            tex: None,
            soft,
        }
    }

    /// Whether the blot goes through SAI's soft (non-sharp) kernel.
    pub(crate) fn soft_blot(&self) -> bool {
        self.soft && self.blot.is_some()
    }

    /// The blot part of [`Self::apply`] alone.
    pub(crate) fn apply_blot(&self, cov: f32, x: i32, y: i32) -> f32 {
        match &self.blot {
            Some((t, [a, b, c])) => (cov * b - t.at(x, y) as f32 * a - c).clamp(0.0, 1.0),
            None => cov,
        }
    }

    /// The brush-texture part of [`Self::apply`] alone.
    pub(crate) fn apply_texture(&self, cov: f32, x: i32, y: i32) -> f32 {
        let mut cov = cov;
        if let Some((t, s)) = &self.tex {
            let g = t.at(x, y);
            let v = 0x4000 - ((((g * 257) >> 1) + 1) >> 1);
            let sub = ((v * s) >> 8).min(0xffff);
            let q = ((cov * 16384.0) as u32).saturating_sub(sub);
            cov = q as f32 * (1.0 / 16384.0);
        }
        cov
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(value: u8) -> GrainTiles {
        GrainTiles {
            tx0: 0,
            ty0: 0,
            nx: 1,
            tiles: vec![vec![value; TILE * TILE].into()],
        }
    }

    #[test]
    fn native_repeat_shares_samples_across_negative_tiles_and_inversions() {
        let tex = Arc::new(Texture {
            width: TILE,
            height: TILE,
            gray: (0..TILE * TILE)
                .map(|i| (i * 73 + i / TILE) as u8)
                .collect(),
        });
        for (paper, inverted) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut g = Grain::test_pattern(0.0, 1.0, paper).unwrap();
            g.texture = Some((tex.clone(), 1.0, 100));
            g.inverted[1] = inverted;
            let t = g.tiles(1, -4, -1, TILE_I32, 3).unwrap();
            assert_eq!(t.tiles.len(), 6);
            assert!(t.tiles.iter().all(|p| Arc::ptr_eq(&t.tiles[0], p)));
            let mut expected = texture::sample(&tex, 100, -TILE_I32, -TILE_I32, TILE, TILE);
            if paper {
                for chunk in expected.as_chunks_mut::<4>().0 {
                    *chunk = u32::from_le_bytes(*chunk).wrapping_neg().to_le_bytes();
                }
            }
            if inverted {
                expected.iter_mut().for_each(|v| *v = 255 - *v);
            }
            assert_eq!(&*t.tiles[0], expected);
        }
    }

    #[test]
    fn white_texture_keeps_coverage_and_black_removes_it() {
        let white = DabGrain {
            blot: None,
            tex: Some((flat(255), 256)),
            soft: false,
        };
        assert!((white.apply(0.8, 3, 3) - 0.8).abs() < 1e-3);
        let black = DabGrain {
            blot: None,
            tex: Some((flat(0), 256)),
            soft: false,
        };
        assert_eq!(black.apply(0.8, 3, 3), 0.0);
        // half strength on black: half of the full coverage is taken away
        let half = DabGrain {
            blot: None,
            tex: Some((flat(0), 128)),
            soft: false,
        };
        assert!((half.apply(1.0, 3, 3) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn blot_thresholds_the_edge() {
        // hardest step, full strength: dark texture eats the edge, the
        // middle (coverage 1) survives where the texture is light
        let h = 4;
        let a = (BLOT_B[h] * BLOT_D[h] / 255.0) as f32;
        let g = |v| DabGrain {
            blot: Some((flat(v), [a, BLOT_B[h] as f32, BLOT_C[h] as f32])),
            tex: None,
            soft: false,
        };
        assert_eq!(g(0).apply(1.0, 0, 0), 1.0);
        assert_eq!(g(255).apply(0.3, 0, 0), 0.0);
        assert!(g(255).apply(1.0, 0, 0) < g(0).apply(1.0, 0, 0));
    }

    #[test]
    fn texture_strength_is_8_8_fixed_point_wrapping_below_zero() {
        let cases = [
            (0.0, 0),
            (-0.0, 0),
            (1.5 / 256.0, 1),
            (1.0, 256),
            (128.25, 0x8040),
            (255.0, 0xff00),
            (300.0, 0xff00),
            (f64::NAN, 0xff00),
            (f64::INFINITY, 0xff00),
            // truncation toward zero, then wrap modulo 2^16
            (-0.5 / 256.0, 0),
            (-1.0 / 256.0, 0xffff),
            (-1.0, 0xff00),
            (-256.0, 0),
            (-1e300, 0),
            (f64::NEG_INFINITY, 0),
        ];
        for (s, fixed) in cases {
            assert_eq!(texture_strength_8_8(s), fixed, "{s}");
        }
    }

    #[test]
    fn apply_is_blot_then_texture() {
        let h = 2;
        let a = (BLOT_B[h] * BLOT_D[h] * 0.5 / 255.0) as f32;
        let g = DabGrain {
            blot: Some((flat(100), [a, BLOT_B[h] as f32, BLOT_C[h] as f32])),
            tex: Some((flat(40), 200)),
            soft: true,
        };
        for cov in [0.0, 0.4, 0.7, 1.0] {
            let both = g.apply(cov, 5, 9);
            assert_eq!(both, g.apply_texture(g.apply_blot(cov, 5, 9), 5, 9));
        }
        assert!(g.soft_blot());
        let no_blot = DabGrain {
            blot: None,
            tex: Some((flat(40), 200)),
            soft: true,
        };
        // the soft kernel is a blot kernel: a texture alone is not affected
        assert!(!no_blot.soft_blot());
    }
}
