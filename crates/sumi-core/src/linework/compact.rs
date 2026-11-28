//! Coverage for an untextured round pen path that fits in a small scratch rectangle.
//! An interactive stroke keeps replacement tiles after each input point. A path
//! redraw only needs its final coverage over the original pixels.

use super::*;
use crate::dab::{Dab, DabInput, step_factor};
use crate::tile::{ONE, TILE, expand, quantize};

struct Tip {
    pressure: f32,
    density: f32,
    dab: Dab,
    diameter: f32,
    step: f32,
    opacity: Option<f32>,
}

impl Tip {
    // With unchanged pressure and density, both the geometry and the iterative
    // opacity solve are identical for every dab. Share that solve along the line.
    fn new(brush: &BrushParams, pressure: f32, density: f32) -> Self {
        let diameter = brush.diameter_at(pressure);
        let softness = 1.0 - brush.hardness.clamp(0.0, 1.0);
        let dab = Dab::new(DabInput {
            diameter,
            softness,
            density: brush.density,
            density_factor: if brush.density > 0.0 {
                density / brush.density
            } else {
                0.0
            },
            density_scale: 1.0 - brush.sharpness.clamp(0.0, 1.0),
            flat: false,
            ver1: brush.ver1_density,
            amplify: brush.amplify,
            amplify_by_pressure: false,
            taper: 0.0,
        });
        let step = step_factor(dab.step_diameter, softness) * dab.step_size;
        let step = if brush.details.flatten && brush.hardness == 1.0 {
            step.min((diameter * 0.5).sqrt().max(0.5)).max(0.05)
        } else {
            step.max(0.05)
        };
        Self {
            pressure,
            density,
            dab,
            diameter,
            step,
            opacity: None,
        }
    }

    fn update(&mut self, brush: &BrushParams, pressure: f32, density: f32) {
        if self.pressure != pressure || self.density != density {
            *self = Self::new(brush, pressure, density);
        }
    }
}

pub(super) struct Coverage {
    x0: i32,
    y0: i32,
    width: usize,
    height: usize,
    pixels: Vec<u16>,
}

impl Coverage {
    fn new(samples: &[(Pt, f64)], size: (u32, u32), brush_size: f32) -> Option<Self> {
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        for &(point, _) in samples {
            for i in 0..2 {
                let p = point[i] as f32;
                if !p.is_finite() {
                    return None;
                }
                lo[i] = lo[i].min(p);
                hi[i] = hi[i].max(p);
            }
        }
        // This is an allocation estimate. Each actual dab checks its bounds
        // before painting, so a wider tip can fall back without clipping pixels.
        let pad = brush_size + 4.0;
        let from = |v: f32, end: u32| ((v - pad).floor() as i32).clamp(0, end as i32);
        let to = |v: f32, end: u32| {
            ((v + pad).ceil() as i32)
                .saturating_add(1)
                .clamp(0, end as i32)
        };
        let x0 = from(lo[0], size.0);
        let y0 = from(lo[1], size.1);
        let width = (to(hi[0], size.0) - x0) as usize;
        let height = (to(hi[1], size.1) - y0) as usize;
        let area = width.checked_mul(height)?;
        // Long diagonals and broad strokes are cheaper in sparse tiles.
        if area > TILE * TILE {
            return None;
        }
        Some(Self {
            x0,
            y0,
            width,
            height,
            pixels: vec![0; area],
        })
    }

    fn stamp(&mut self, x: f32, y: f32, tip: &mut Tip, size: (u32, u32)) -> bool {
        if tip.density <= 0.0 || tip.diameter <= 0.05 {
            return true;
        }
        let reach = tip.dab.outer() + 1.0;
        let xa = ((x - reach).floor() as i32).max(0);
        let xb = ((x + reach).ceil() as i32).min(size.0 as i32 - 1);
        let ya = ((y - reach).floor() as i32).max(0);
        let yb = ((y + reach).ceil() as i32).min(size.1 as i32 - 1);
        if xa > xb || ya > yb {
            return true;
        }
        if xa < self.x0
            || ya < self.y0
            || xb - self.x0 >= self.width as i32
            || yb - self.y0 >= self.height as i32
        {
            return false;
        }
        let opacity = *tip.opacity.get_or_insert_with(|| tip.dab.opacity(tip.step));
        let round = tip.dab.coverage(reach - 1.0) <= 0.0;
        let inner = (tip.dab.inner_radius() - 1e-3).max(0.0);
        let flat_r2 = inner * inner;
        let flat_a = (tip.dab.coverage(0.0) * opacity * f32::from(ONE) + 0.5) as u32;
        for py in ya..=yb {
            let cy = py as f32 + 0.5 - y;
            let (mut left, mut right) = (xa, xb);
            if round {
                let w2 = reach * reach - cy * cy;
                if w2 < 0.0 {
                    continue;
                }
                let w = w2.sqrt() + 1.0;
                left = left.max((x - 0.5 - w).floor() as i32);
                right = right.min((x - 0.5 + w).ceil() as i32);
            }
            let row = (py - self.y0) as usize * self.width;
            for px in left..=right {
                let cx = px as f32 + 0.5 - x;
                let d2 = cx * cx + cy * cy;
                let a = if d2 < flat_r2 {
                    flat_a
                } else {
                    (tip.dab.coverage(d2.sqrt()) * opacity * f32::from(ONE) + 0.5) as u32
                };
                let dest = &mut self.pixels[row + (px - self.x0) as usize];
                let old = u32::from(*dest);
                let one = u32::from(ONE);
                *dest = (old + ((one - old) * a + one / 2) / one).min(one) as u16;
            }
        }
        true
    }

    pub(super) fn composite(&self, scratch: &mut Layer, color: Color) {
        let [r, g, b] = color.to_f32();
        for (dy, mut row) in self.pixels.chunks(self.width.max(1)).enumerate() {
            let y = self.y0 + dy as i32;
            let mut x = self.x0;
            while !row.is_empty() {
                let offset = x as usize % TILE;
                let n = row.len().min(TILE - offset);
                let (span, rest) = row.split_at(n);
                if span.iter().any(|&v| v != 0) {
                    let tile = scratch
                        .tiles
                        .entry(tile_key(x, y))
                        .or_insert_with(Tile::transparent);
                    let start = (y as usize % TILE) * TILE + offset;
                    for (&m, dest) in span.iter().zip(&mut tile.raw_mut()[start..start + n]) {
                        if m == 0 {
                            continue;
                        }
                        let a = f32::from(m) / f32::from(ONE);
                        let inv = 1.0 - a;
                        let px = expand(*dest);
                        *dest = quantize([
                            r * a + px[0] * inv,
                            g * a + px[1] * inv,
                            b * a + px[2] * inv,
                            a + px[3] * inv,
                        ]);
                    }
                }
                row = rest;
                x += n as i32;
            }
        }
    }
}

pub(super) fn rasterize(
    brush: &BrushParams,
    size: (u32, u32),
    samples: &[(Pt, f64)],
    width_scale: f64,
    densities: &[f64],
) -> Option<Coverage> {
    let &(q, pr) = samples.first()?;
    let mut mask = Coverage::new(samples, size, brush.size)?;
    let pressure = |v: f64| (v * width_scale).clamp(0.0, 1.0) as f32;
    let density = |i| {
        densities.get(i).map_or(brush.density, |&v: &f64| {
            (brush.density * v as f32).clamp(0.0, 1.0)
        })
    };
    let mut prev = [q[0] as f32, q[1] as f32];
    let mut prev_pressure = pressure(pr);
    if !prev_pressure.is_finite() || !density(0).is_finite() {
        return None;
    }
    let mut tip = Tip::new(brush, prev_pressure, density(0));
    if !mask.stamp(prev[0], prev[1], &mut tip, size) {
        return None;
    }
    let mut carry = 0.0;
    // Keep the brush walk in canvas f32 coordinates, including the carry
    // between sample points. Only coverage storage has a local origin.
    for (i, &(q, pr)) in samples.iter().enumerate().skip(1) {
        let (x, y, next_pressure) = (q[0] as f32, q[1] as f32, pressure(pr));
        let (dx, dy) = (x - prev[0], y - prev[1]);
        let len = (dx * dx + dy * dy).sqrt();
        let d = density(i);
        if !len.is_finite() || !next_pressure.is_finite() || !d.is_finite() {
            return None;
        }
        let mut pos = 0.0;
        let mut p = prev_pressure;
        if len > 0.0 {
            loop {
                tip.update(brush, p, d);
                let need = (tip.step - carry).max(0.0);
                if pos + need > len {
                    carry += len - pos;
                    break;
                }
                pos += need;
                let t = pos / len;
                p = prev_pressure + (next_pressure - prev_pressure) * t;
                tip.update(brush, p, d);
                if !mask.stamp(prev[0] + dx * t, prev[1] + dy * t, &mut tip, size) {
                    return None;
                }
                carry = 0.0;
            }
        }
        prev = [x, y];
        prev_pressure = next_pressure;
    }
    Some(mask)
}
