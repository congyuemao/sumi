//! One round dab: its size and edge, an edge profile picked from tables,
//! and the per-dab opacity found by a solver so that overlapping dabs along
//! the stroke axis add up to the requested density.
//!
//! Ported from GrazySAI (`crates/paint-core/src/dab.rs`, commit 0dece6f,
//! MIT License, Copyright (c) 2026 grazyping); see THIRD-PARTY-NOTICES.md
//! and GrazySAI `docs/13-thin-brushes.md`.

use std::sync::OnceLock;

/// Edge profile tables, values 0..=1 (u16 with 16384 = 1 in SAI).
struct Tables {
    /// Squared cosine with 64, 256, 1024 and 4096 entries.
    cos2: [Vec<f32>; 4],
    /// 17 "ramps" × 8 blends with the squared cosine, 64 entries each:
    /// `ramp[k][j]`.
    ramp: Vec<Vec<Vec<f32>>>,
}

/// Table values are stored in 1/16384 steps (truncated to 16 bits).
fn q(v: f64) -> f32 {
    ((v * 16384.0) as i64 as i16 as u16) as f32 * (1.0 / 16384.0)
}

fn cos2_table(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            if i + 1 == n {
                return 0.0;
            }
            let c = ((i as f64 * std::f64::consts::PI) / (n - 1) as f64).cos() * 0.5 + 0.5;
            q(c * c)
        })
        .collect()
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let cos2 = [
            cos2_table(64),
            cos2_table(256),
            cos2_table(1024),
            cos2_table(4096),
        ];
        let raw16 = |v: f32| (v * 16384.0).round() as i32;
        let ramp = (0..17)
            .map(|k| {
                let c = k as f64 * 0.0625 * 0.85;
                let base: Vec<i32> = (0..64)
                    .map(|i| {
                        if i == 63 {
                            return 0;
                        }
                        let t = (63 - i) as f64 / 63.0;
                        (((t * t * t - t) * c + t) * 16384.0) as i64 as i32
                    })
                    .collect();
                (0..8)
                    .map(|j| {
                        let w = j as f64 * 0.125;
                        (0..64)
                            .map(|i| {
                                if i == 63 {
                                    return 0.0;
                                }
                                let b = base[i] as f64;
                                let v = ((raw16(cos2[0][i]) as f64 - b) * w + b) as i64;
                                v as f32 / 16384.0
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect();
        Tables { cos2, ramp }
    })
}

/// SAI's approximate power: x^p through a series expansion of the logarithm.
pub(crate) fn approx_pow(x: f64, p: f64) -> f64 {
    let d = x - 1.0;
    let d2 = d * d;
    let d4 = d2 * d2;
    let d8 = d4 * d4;
    let l = d - (d2 + d4 + d8 + d8 * d8) * 0.7;
    let a = 1.0 - p;
    x / (a * l + 1.0 + a * a * l * l * 0.5)
}

/// What a dab is built from.
#[derive(Clone, Copy, Debug)]
pub struct DabInput {
    /// Diameter, pressure already applied.
    pub diameter: f32,
    /// Softness of the hardness step: 0 = hardest, 1 = softest.
    pub softness: f32,
    /// Brush density 0..=1.
    pub density: f32,
    /// Density multiplier from pressure (1 when pressure does not affect
    /// density).
    pub density_factor: f32,
    /// `1 − Sharpness` (Sharpness defaults to 0, so normally 1).
    pub density_scale: f32,
    /// The hardest step is drawn flat (ordinary tools at softness 0; never
    /// on linework layers). GrazySAI `docs/13-thin-brushes.md`, section 4.
    pub flat: bool,
    /// "Ver1 Prs Spec.": version-1 pressure-on-density rule. The dab opacity
    /// is solved without pressure and multiplied by `pressure^1.2`; the edge
    /// is computed the old way. On by default for Marker and Watercolor.
    pub ver1: bool,
    /// Watercolor below its "blur pressure": `1 − pressure / threshold`
    /// (else 0). The edge gets softer and wider.
    pub taper: f32,
    /// "Amplify Density", 0..=1. Watercolor and Marker default to 0.5.
    pub amplify: f32,
    /// Blurring brush (Watercolor): the amplify gain grows with pressure only.
    /// Fitted to the running program (GrazySAI `docs/16-mixing.md`).
    pub amplify_by_pressure: bool,
}

/// A ready dab.
#[derive(Clone, Debug)]
pub struct Dab {
    /// Inside this radius coverage is full.
    pub inner: f32,
    /// Edge width.
    pub edge: f32,
    profile: &'static [f32],
    /// Opacity multiplier for brushes thinner than their edge.
    pub thin: f32,
    /// Distance to the next dab, px (before the step factor is applied).
    pub step_size: f32,
    /// Diameter the step factor is computed from.
    pub step_diameter: f32,
    solve: &'static [f32],
    solve_inner: f32,
    solve_width: f32,
    target: f32,
    /// Solver target (without pressure for "Ver1") and the multiplier applied
    /// after solving.
    solve_target: f32,
    ver1_scale: f32,
    /// Opacity multiplier from Amplify Density (1 = none).
    amplify_gain: f32,
    amplify_mix: f32,
    ver1: bool,
    /// Hardest step: edge by the formula `((f³ − f)·a + f)` from `inner` over
    /// `edge`, not from a table.
    hard: Option<f32>,
    /// Hardest step from 20 px: the shape for the stroke mask (inner radius,
    /// edge, bulge). A dab's coverage never exceeds the maximum of these
    /// shapes.
    pub mask: Option<(f32, f32, f32)>,
}

impl Dab {
    pub fn new(i: DabInput) -> Dab {
        let t = tables();
        let d = i.diameter as f64;
        let ds = i.density_scale as f64;
        // size and edge
        let e = (d - 1.0).clamp(0.0, 1.0);
        let sharp = if i.ver1 {
            (i.density as f64 * i.density_factor as f64 * 0.6 + 0.4) * ds * (e * 0.4 + 0.6)
        } else {
            i.density as f64 * ds * i.density_factor as f64 * (e * 0.4 + 0.6)
        };
        let a = i.amplify.clamp(0.0, 1.0) as f64;
        let (mut sharp, mut d, mut gain) = (sharp, d, 1.0);
        if a > 0.0 {
            // Amplify Density: a sharper edge, thin brushes pulled towards
            // the sizes from the size table, and the dab opacity multiplied by
            // `gain` (which grows with size and pressure).
            let f = i.density_factor as f64;
            let q = ((f - 0.5).clamp(0.0, 0.5) * 2.0).powi(2);
            let big = (d - 10.0).clamp(0.0, 10.0);
            let mid = d.clamp(1.0, 3.0);
            let tiny = ((1.0 - d.min(1.0)) * a * 2.0).min(1.0);
            gain = ((1.0 - q) * big * 0.1 + q) * a + 1.0;
            if i.amplify_by_pressure {
                gain = q * a + 1.0;
            }
            sharp *= (1.0 - (mid - 1.0) * 0.5 * a * 0.2) * (1.0 - tiny);
            if d < 10.0 {
                const SIZES: [f64; 21] = [
                    0.0, 0.6, 1.15, 1.35, 1.6, 2.0, 2.6, 3.4, 3.8, 4.2, 4.6, 5.2, 5.7, 6.2, 6.8,
                    7.3, 7.8, 8.4, 9.0, 9.5, 10.0,
                ];
                let x = (d * 2.0).max(0.0);
                let k = (x as usize).min(19);
                let t = x - k as f64;
                d += (SIZES[k] + (SIZES[k + 1] - SIZES[k]) * t - d) * a;
            }
        }
        let mut edge_min = sharp + 1.0;
        let d5 = d - (ds + 1.0) * e * 0.1;
        let mut thin = 1.0;
        if d5 < edge_min {
            thin = d5 / edge_min;
            edge_min = approx_pow(thin, 1.35) * sharp + 1.0;
        }
        let size = d5.max(edge_min);
        let radius = (size - edge_min) * 0.5;
        // the density the solver aims for
        let target = i.density as f64 * (0.999 - (ds * 0.009 + 0.01) * (1.0 - (d / 6.0).min(1.0)))
            + (d * 4.5e-5).min(0.0009);
        let target_p = target * i.density_factor as f64;
        let mut small = d.min(1.0);
        if ds < 1.0 || a > 0.0 {
            let x = (1.0 - ds).max(a);
            small = (1.0 - x * 0.8) * small + x * 0.8;
        }
        let mix = small * target_p * 0.8 + ds * 0.2;
        let mut hard = None;
        let mut hard_solve: Option<(f64, f64)> = None;
        let mut mask = None;
        let taper = i.taper.clamp(0.0, 1.0) as f64;
        let (inner, edge, profile, solve): (f64, f64, &'static [f32], &'static [f32]) = if i.flat {
            // The hardest step: full
            // coverage up to the radius, then an edge as wide as the minimum
            // edge; opacity from the linear table with edge
            // `max(0.18·r, min edge)`. Watercolor below its blur pressure
            // gets a softer edge and a radius larger by `taper/2`.
            let r = radius * (1.0 + taper * 0.5);
            let th = taper * 0.5;
            let e = (r * 0.18).max(edge_min);
            let e2 = e + (edge_min - e) * (th * 10.0).min(1.0);
            let cov_edge = th * r + edge_min;
            let solve_edge = r * th + e2;
            hard_solve = Some(((r + edge_min - cov_edge).max(0.0), solve_edge));
            if d >= 20.0 {
                // From 20 px: the edge is cos² over the solver width, capped
                // from above by the stroke mask.
                let ds2 = ds * 0.2;
                mask = Some((
                    (r - ds2).max(0.0) as f32,
                    (edge_min + ds2) as f32,
                    (mix * 0.85) as f32,
                ));
                (
                    (r + edge_min - cov_edge).max(0.0),
                    solve_edge,
                    &t.cos2[0],
                    &t.ramp[0][0],
                )
            } else {
                hard = Some((mix * 0.85) as f32);
                (
                    (r + edge_min - cov_edge).max(0.0),
                    cov_edge,
                    &t.ramp[0][0],
                    &t.ramp[0][0],
                )
            }
        } else {
            // Watercolor below its blur pressure: softness grows towards
            // (s + 1) / 2.
            let s = i.softness as f64;
            let s = s + ((s + 1.0) * 0.5 - s) * taper;
            let inner = (1.0 - s) * radius;
            let edge = s * radius * 1.7 + edge_min;
            if edge >= edge_min * 2.0 {
                let tab: &'static [f32] = if d >= 1024.0 {
                    &t.cos2[3]
                } else if d >= 256.0 {
                    &t.cos2[2]
                } else {
                    &t.cos2[1]
                };
                (inner, edge, tab, tab)
            } else {
                let j = (((edge - edge_min) / edge_min * 8.0) as i32).min(7) as usize;
                let k = ((mix * 16.0) as i32).min(16) as usize;
                (inner, edge, &t.ramp[k][j], &t.ramp[0][j])
            }
        };
        let (solve_inner, solve_edge) = hard_solve.unwrap_or((inner, edge));
        let solve_width = (target_p * 3.0 - small * 0.8).max(solve_edge);
        Dab {
            inner: inner as f32,
            edge: edge as f32,
            profile,
            thin: thin as f32,
            step_size: size as f32,
            step_diameter: d5 as f32,
            solve,
            solve_inner: solve_inner as f32,
            solve_width: solve_width as f32,
            target: target_p as f32,
            solve_target: if i.ver1 { target } else { target_p } as f32,
            amplify_gain: gain as f32,
            ver1: i.ver1,
            hard,
            mask,
            amplify_mix: if a > 0.0 { target_p as f32 } else { 0.0 },
            ver1_scale: if i.ver1 {
                (i.density_factor as f64).max(0.0).powf(1.2)
            } else {
                1.0
            } as f32,
        }
    }

    pub fn outer(&self) -> f32 {
        self.inner + self.edge
    }

    /// Radius inside which coverage is constant.
    pub fn inner_radius(&self) -> f32 {
        self.inner
    }

    #[cfg(target_arch = "x86_64")]
    pub(crate) fn table_profile(&self) -> Option<&[f32]> {
        self.hard.is_none().then_some(self.profile)
    }

    /// Coverage at distance `dist` from the center (pixel centers): the table
    /// value without interpolation.
    pub fn coverage(&self, dist: f32) -> f32 {
        if let Some(a) = self.hard {
            // f = 1 − max(0, d − inner)/edge, then (f³ − f)·a + f
            let f = (1.0 - (dist - self.inner).max(0.0) / self.edge).max(0.0);
            return (f * f * f - f) * a + f;
        }
        let n = self.profile.len();
        let u = (dist.min(self.outer()) - self.inner).max(0.0);
        let idx = (u * ((n - 1) as f32 + 0.001) / self.edge) as usize;
        self.profile[idx.min(n - 1)]
    }

    /// Opacity of one dab when dabs are `step` px apart
    /// (solved), including the thin-brush attenuation.
    pub fn opacity(&self, step: f32) -> f32 {
        let target = self.solve_target as f64;
        if (self.target as f64) < 3.0517578125e-05 || target < 3.0517578125e-05 {
            return 0.0;
        }
        let n = self.solve.len();
        let (inner, width, step) = (
            self.solve_inner as f64,
            self.solve_width as f64,
            step as f64,
        );
        // The solver samples at most fifty positions. Keep that bounded
        // working set on the stack; the samples and their iteration order
        // are identical for both evaluations of the opacity curve.
        let mut samples = [0.0; 50];
        let mut count = 0;
        let mut pos = 0.0;
        if inner + width > 0.0 {
            while count < samples.len() {
                let u = (pos - inner).max(0.0);
                let idx = (u * ((n - 1) as f64 + 0.001) / width) as usize;
                samples[count] = self.solve[idx.min(n - 1)] as f64;
                count += 1;
                pos += step;
                if pos >= inner + width {
                    break;
                }
            }
        }
        let samples = &samples[..count];
        if samples.is_empty() {
            return 0.0;
        }
        const H: f64 = 9.5367431640625e-07;
        let mut a = H;
        for _ in 0..30 {
            // Evaluate the two nearby opacities in one walk. Each product
            // keeps its original order and rounding, including both factors
            // for the samples on either side of the dab center.
            let a0 = a - H;
            let mut rest = 1.0 - a * samples[0];
            let mut rest0 = 1.0 - a0 * samples[0];
            for s in &samples[1..] {
                let k = 1.0 - a * s;
                let k0 = 1.0 - a0 * s;
                rest = k * rest * k;
                rest0 = k0 * rest0 * k0;
            }
            let f = (1.0 - rest) - target;
            if f >= -H {
                break;
            }
            let f0 = (1.0 - rest0) - target;
            a += (H / (f - f0)) * -f;
        }
        let mut o = a * self.thin as f64;
        let gain = self.amplify_gain as f64;
        if self.ver1 {
            // "Ver1": the gain multiplies the opacity directly.
            o = (o * gain).min(1.0);
        } else if self.amplify_mix > 0.0 {
            // Normal rule: towards the amplified opacity by the share of the
            // target density.
            o += ((o * gain).min(1.0) - o) * self.amplify_mix as f64;
        }
        (o.min(1.0) * self.ver1_scale as f64) as f32
    }
}

/// The step factor: from `small` for tiny brushes down
/// to `large` for big ones (about 1 px at the small end).
pub fn step_factor(diameter: f32, softness: f32) -> f32 {
    let large = 0.04 + 0.12222222 * (softness - 0.1).max(0.0);
    let small = 0.15;
    if diameter > 1.0 {
        (1.0 / ((diameter - 1.0) * 0.5 + 1.0)) * (small - large) + large
    } else {
        small
    }
}

#[cfg(test)]
mod opacity_tests {
    use super::*;

    #[test]
    fn dab_opacity_matches_reference() {
        let mut seed = 0x71da_b123u32;
        let mut unit = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / 16777215.0
        };
        for i in 0..2048 {
            let dab = Dab::new(DabInput {
                diameter: 0.1 + 999.9 * unit(),
                softness: unit(),
                density: unit(),
                density_factor: unit(),
                density_scale: unit(),
                flat: i % 2 == 0,
                ver1: i % 3 == 0,
                amplify: unit(),
                amplify_by_pressure: i % 5 == 0,
                taper: unit(),
            });
            for step in [0.05, 1.0, dab.step_size * unit(), dab.outer() + 1.0] {
                assert_eq!(
                    dab.opacity(step).to_bits(),
                    dab.reference_opacity(step).to_bits(),
                    "{i}/{step}"
                );
            }
        }
    }

    impl Dab {
        fn reference_opacity(&self, step: f32) -> f32 {
            let target = self.solve_target as f64;
            if (self.target as f64) < 3.0517578125e-05 || target < 3.0517578125e-05 {
                return 0.0;
            }
            let n = self.solve.len();
            let (inner, width, step) = (
                self.solve_inner as f64,
                self.solve_width as f64,
                step as f64,
            );
            let mut samples = Vec::with_capacity(50);
            let mut pos = 0.0;
            if inner + width > 0.0 {
                while samples.len() < 50 {
                    let u = (pos - inner).max(0.0);
                    let idx = (u * ((n - 1) as f64 + 0.001) / width) as usize;
                    samples.push(self.solve[idx.min(n - 1)] as f64);
                    pos += step;
                    if pos >= inner + width {
                        break;
                    }
                }
            }
            if samples.is_empty() {
                return 0.0;
            }
            let total = |a: f64| {
                let mut rest = 1.0 - a * samples[0];
                for s in &samples[1..] {
                    let k = 1.0 - a * s;
                    rest = k * rest * k;
                }
                1.0 - rest
            };
            const H: f64 = 9.5367431640625e-07;
            let mut a = H;
            for _ in 0..30 {
                let f = total(a) - target;
                if f >= -H {
                    break;
                }
                let f0 = total(a - H) - target;
                a += (H / (f - f0)) * -f;
            }
            let mut o = a * self.thin as f64;
            let gain = self.amplify_gain as f64;
            if self.ver1 {
                // "Ver1": the gain multiplies the opacity directly.
                o = (o * gain).min(1.0);
            } else if self.amplify_mix > 0.0 {
                // Normal rule: towards the amplified opacity by the share of the
                // target density.
                o += ((o * gain).min(1.0) - o) * self.amplify_mix as f64;
            }
            (o.min(1.0) * self.ver1_scale as f64) as f32
        }
    }
}
