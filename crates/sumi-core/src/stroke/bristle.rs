//! Bristle tuft state and placement.

use super::*;

/// How far the tufts spread relative to the brush radius (GrazySAI: the
/// live SAI's band is 47 px wide at size 50 with its Bristle.bmp).
const HAIR_SPREAD: f32 = 1.13;

/// Tuft diameter: 0.2 times Hair Size times the size (0.1 of the size at
/// 50, as the live SAI), with Hair Min by pressure.
pub(super) fn hair_diameter(b: &Bristle, diameter: f32, pressure: f32) -> f32 {
    (diameter * 0.2 * b.hair_size)
        .max(diameter * 0.002)
        .max(0.3)
        * (b.hair_min + (1.0 - b.hair_min) * pressure.clamp(0.0, 1.0))
}

/// The tufts of one stroke: offsets with their random spread, and the
/// smoothed stroke direction.
pub(super) struct Hairs {
    offsets: Vec<(f32, f32)>,
    angle: Option<f32>,
    turns: std::collections::VecDeque<f32>,
    prev: Option<(f32, f32)>,
}

impl Hairs {
    fn new(tufts: &[(f32, f32)], randomize: f32, p: StrokePoint) -> Self {
        // the spread uses its own generator seeded by the first point, so a
        // replayed stroke gives the same pixels (SAI uses rand())
        let mut seed = 0x2545_f491u32 ^ (p.x.to_bits() ^ p.y.to_bits().rotate_left(7));
        let mut rnd = move || {
            seed = seed.wrapping_mul(214_013).wrapping_add(2_531_011);
            ((seed >> 16) & 0x7fff) as f32 / 32767.0 - 0.5
        };
        let offsets = tufts
            .iter()
            .map(|&(x, y)| {
                let (u, v) = (-y, x);
                let ju = if u < 1.0 {
                    rnd() * (1.0 - u).max(0.0).sqrt()
                } else {
                    0.0
                };
                let jv = if v < 1.0 {
                    rnd() * (1.0 - v).max(0.0).sqrt()
                } else {
                    0.0
                };
                (u + ju * randomize, v + jv * randomize)
            })
            .collect();
        Hairs {
            offsets,
            angle: None,
            turns: Default::default(),
            prev: None,
        }
    }

    /// Follow the stroke to `p`; false while there is no direction yet.
    fn turn_to(&mut self, p: StrokePoint, detect_turn: bool) -> bool {
        let prev = self.prev.replace((p.x, p.y));
        let Some((px, py)) = prev else {
            return false;
        };
        let (dx, dy) = (p.x - px, p.y - py);
        if dx.hypot(dy) > 1e-3 {
            let raw = dy.atan2(dx);
            match self.angle {
                None => self.angle = Some(raw),
                Some(a) => {
                    let mut d = raw - a;
                    while d > std::f32::consts::PI {
                        d -= std::f32::consts::TAU;
                    }
                    while d < -std::f32::consts::PI {
                        d += std::f32::consts::TAU;
                    }
                    // SAI 2 resets turn tracking when the heading changes by 90 degrees or more.
                    // Sumi restarts its direction average at the new heading.
                    if detect_turn && d.abs() >= std::f32::consts::FRAC_PI_2 {
                        self.turns.clear();
                        self.angle = Some(raw);
                        return true;
                    }
                    let n = self.turns.len().min(15);
                    let avg = (d + self.turns.iter().rev().take(n).sum::<f32>()) / (n + 1) as f32;
                    self.turns.push_back(avg);
                    if self.turns.len() > 16 {
                        self.turns.pop_front();
                    }
                    self.angle = Some(a + avg);
                }
            }
        }
        self.angle.is_some()
    }
}

impl StrokeBuilder {
    pub(super) fn bristle_params(&self) -> Bristle {
        self.brush
            .shape
            .as_ref()
            .map(|s| s.bristle)
            .unwrap_or_default()
    }

    /// Each tuft traces a line of hard dabs (GrazySAI `bristle_dab`).
    /// Offset the tuft by (-y, x) times 1.13 times the brush radius, then
    /// rotate it with the average of the last 16 turns.
    pub(super) fn bristle_dab(
        &mut self,
        p: StrokePoint,
        tufts: &[(f32, f32)],
        diameter: f32,
        density: f32,
    ) {
        let b = self.bristle_params();
        let hairs = self
            .hairs
            .get_or_insert_with(|| Hairs::new(tufts, b.randomize, p));
        if b.direction == 1 && !hairs.turn_to(p, self.brush.details.detect_turn) {
            return; // no direction yet
        }
        let angle = match b.direction {
            1 => hairs.angle.unwrap_or(0.0),
            2 => (p.tip_angle.unwrap_or(0.0) % 360.0).to_radians(),
            _ => 0.0,
        };
        let offsets = std::mem::take(&mut hairs.offsets);
        let (sn, cs) = angle.sin_cos();
        let radius = diameter / 2.0 * HAIR_SPREAD;
        let hair_d = hair_diameter(&b, diameter, p.pressure);
        // tufts use their own hard dab: the brush softness does not apply
        let dab = self.sai_dab_with(p.pressure, hair_d, 1.0);
        let opacity = dab.opacity(self.step_at(p.pressure));
        let shape = Shape::new(dab, opacity);
        for &(u, v) in &offsets {
            let (ox, oy) = (u * radius, v * radius);
            let q = StrokePoint {
                x: p.x + ox * cs - oy * sn,
                y: p.y + ox * sn + oy * cs,
                ..p
            };
            self.emit(q, shape.clone(), hair_d, density, true);
        }
        if let Some(h) = self.hairs.as_mut() {
            h.offsets = offsets;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::pt;
    use super::*;

    #[test]
    fn mixing_strokes_match_original_tile_hashes() {
        use crate::{Color, brush::BrushShape};

        // FNV-1a over sorted tile keys and all stored u16 channels, in little
        // endian order. These goldens were recorded before the mixing-path
        // optimization; do not regenerate them to accommodate renderer changes.
        fn tile_hash(tiles: &HashMap<TileKey, Tile>) -> u64 {
            let mut keys: Vec<_> = tiles.keys().copied().collect();
            keys.sort_unstable();
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            let mut add = |bytes: &[u8]| {
                for &byte in bytes {
                    hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
                }
            };
            for key in keys {
                add(&key.0.to_le_bytes());
                add(&key.1.to_le_bytes());
                for pixel in tiles[&key].raw() {
                    for channel in pixel {
                        add(&channel.to_le_bytes());
                    }
                }
            }
            hash
        }

        let mut layer = Layer::new(1, "existing paint");
        for ty in 0..2 {
            for tx in 0..2 {
                let mut tile = Tile::transparent();
                for (i, pixel) in tile.raw_mut().iter_mut().enumerate() {
                    let x = tx * TILE + i % TILE;
                    let y = ty * TILE + i / TILE;
                    let a = if (x / 31 + y / 23).is_multiple_of(5) {
                        0
                    } else {
                        24576
                    };
                    *pixel = [
                        ((x * 37 + y * 13) % (a + 1)) as u16,
                        ((x * 11 + y * 41) % (a + 1)) as u16,
                        (a / 2) as u16,
                        a as u16,
                    ];
                }
                layer.tiles.insert((tx as i32, ty as i32), tile);
            }
        }
        let tufts = Arc::new(
            (0..40)
                .map(|i| (-0.94 + i as f32 * 0.047, (i % 3) as f32 * 0.032 - 0.032))
                .collect::<Vec<_>>(),
        );
        // These legacy command samples must continue to yield the original
        // hashes when read from history, including their pressure defaults.
        let points: Vec<StrokePoint> = serde_json::from_str(
            r#"[
                {"x":180.25,"y":212.75,"pressure":0.35},
                {"x":222.5,"y":246.25,"pressure":0.8},
                {"x":267.75,"y":268.5},
                {"x":299.25,"y":244.75,"pressure":0.55},
                {"x":272.5,"y":222.25,"pressure":0.25},
                {"x":246.75,"y":252.5,"pressure":0.9}
            ]"#,
        )
        .unwrap();
        let mut actual = Vec::new();
        for (tool, size, bristle) in [
            (ToolKind::Brush, 40.0, true),
            (ToolKind::Brush, 280.0, true),
            (ToolKind::Watercolor, 40.0, true),
            (ToolKind::Watercolor, 280.0, true),
            (ToolKind::Marker, 40.0, true),
            (ToolKind::Marker, 280.0, true),
            (ToolKind::Brush, 90.0, false),
        ] {
            let brush = BrushParams {
                size,
                // Brush settings used to record the tile hashes below.
                sharpness: 0.0,
                min_size: 0.5,
                blending: if tool == ToolKind::Watercolor {
                    0.3
                } else {
                    0.0
                },
                persistence: 0.5,
                color: Color([210, 80, 50]),
                shape: bristle.then(|| BrushShape {
                    kind: ShapeKind::Bristle,
                    name: "golden tufts (no external asset)".into(),
                    strength: 1.0,
                    scale: 100,
                    bristle: Bristle::default(),
                }),
                ..tool.preset()
            };
            let mut builder = StrokeBuilder::new(brush, 512, 384).unwrap();
            builder.grain_ready = true;
            builder.bristle = bristle.then(|| tufts.clone());
            for &point in &points {
                builder.push(&layer, point).unwrap();
            }
            builder.finish(&layer);
            let mut painted = layer.clone();
            painted.tiles.extend(builder.into_tiles());
            if let Some(dir) = std::env::var_os("SUMI_DUMP_BRISTLE") {
                let mut keys: Vec<_> = painted.tiles.keys().copied().collect();
                keys.sort_unstable();
                let mut out = Vec::new();
                for key in keys {
                    out.extend([key.0, key.1].iter().flat_map(|v| v.to_le_bytes()));
                    let raw = painted.tiles[&key].raw().iter().flatten();
                    out.extend(raw.flat_map(|c| c.to_le_bytes()));
                }
                let name = format!("bristle-{}.bin", actual.len());
                std::fs::write(std::path::Path::new(&dir).join(name), out).unwrap();
            }
            actual.push(tile_hash(&painted.tiles));
        }
        assert_eq!(
            actual,
            [
                0x6061_bbc9_1f87_90bd, // bristle Brush, 40 px
                0x41b0_d524_7bf3_33a3, // bristle Brush, 280 px
                0x4dcb_a345_e686_957a, // bristle Watercolor, 40 px
                0x0365_56fe_da2c_7eba, // bristle Watercolor, 280 px
                0xb260_880a_bfab_8d7c, // bristle Marker, 40 px
                0x7f50_aca9_2324_9413, // bristle Marker, 280 px
                0x68d9_46ae_71b8_c25d, // plain Brush
            ],
            "original tile hashes: {actual:016x?}"
        );
    }

    #[test]
    fn bristle_rotates_tuft_centres_by_the_selected_channel() {
        let layer = Layer::new(1, "tilt");
        let paint = |mode, angle| {
            let brush = BrushParams {
                size: 40.0,
                shape: Some(crate::brush::BrushShape {
                    kind: ShapeKind::Bristle,
                    name: "single tuft".into(),
                    strength: 1.0,
                    scale: 100,
                    bristle: Bristle {
                        direction: mode,
                        ..Default::default()
                    },
                }),
                ..ToolKind::Pencil.preset()
            };
            let mut b = StrokeBuilder::new(brush, 100, 100).unwrap();
            b.grain_ready = true;
            b.bristle = Some(Arc::new(vec![(0.75, 0.0)]));
            for x in [45.5, 65.5] {
                b.push(
                    &layer,
                    StrokePoint {
                        tip_angle: angle,
                        ..pt(x, 45.5)
                    },
                )
                .unwrap();
            }
            b.finish(&layer);
            let mut painted = layer.clone();
            painted.tiles = b.into_tiles();
            painted
        };
        // Local (-y,x) = (0,0.75), times 20 * 1.13: down 16.95 at
        // zero, left 16.95 at 90°. The horizontal path has heading zero.
        let fixed = paint(0, Some(90.));
        let old = paint(2, None);
        assert_eq!(fixed.tiles[&(0, 0)].raw(), old.tiles[&(0, 0)].raw());
        for horizontal in [fixed, paint(1, Some(90.))] {
            assert!(horizontal.pixel(55, 62)[3] > 0.3);
            assert_eq!(horizontal.pixel(35, 45)[3], 0.);
        }
        let rotated = paint(2, Some(90.));
        assert!(rotated.pixel(35, 45)[3] > 0.3);
        assert_eq!(rotated.pixel(55, 62)[3], 0.);
    }

    #[test]
    fn mixing_tufts_step_finely_enough_not_to_show_beads() {
        let shape = |hair_size| {
            Some(crate::brush::BrushShape {
                kind: ShapeKind::Bristle,
                name: "test".into(),
                strength: 1.0,
                scale: 100,
                bristle: Bristle {
                    hair_size,
                    ..Bristle::default()
                },
            })
        };
        let step = |tool: ToolKind, size: f32| {
            let brush = BrushParams {
                size,
                shape: shape(0.5),
                ..tool.preset()
            };
            let mut b = StrokeBuilder::new(brush, 100, 100).unwrap();
            b.bristle = Some(Arc::new(vec![(0.0, 0.0)]));
            let hair = hair_diameter(&b.bristle_params(), size, 1.0);
            (b.step_at(1.0), hair)
        };
        // a thick tuft on a mixing brush: a tenth of the tuft
        let (s, hair) = step(ToolKind::Brush, 280.0);
        assert!((s - hair * 0.1).abs() < 1e-3, "{s} {hair}");
        // thin tufts keep the quarter step (or 1 px), plain tools a quarter
        let (s, hair) = step(ToolKind::Brush, 20.0);
        assert!((s - (hair * 0.25).clamp(0.25, 1.0).max(hair * 0.1)).abs() < 1e-3);
        let (s, hair) = step(ToolKind::Pencil, 280.0);
        assert!((s - hair * 0.25).abs() < 1e-3, "{s} {hair}");
    }

    #[test]
    fn bristle_paints_separate_tufts() {
        let brush = BrushParams {
            size: 40.0,
            shape: Some(crate::brush::BrushShape {
                kind: ShapeKind::Bristle,
                name: "test".into(),
                strength: 1.0,
                scale: 100,
                bristle: Bristle {
                    hair_size: 0.2,
                    ..Bristle::default()
                },
            }),
            ..ToolKind::Pencil.preset()
        };
        let mut b = StrokeBuilder::new(brush, 200, 100).unwrap();
        // three tufts across the stroke (assets are not needed here)
        b.grain_ready = true;
        b.bristle = Some(Arc::new(vec![(-0.6, 0.0), (0.0, 0.0), (0.6, 0.0)]));
        let layer = Layer::new(1, "t");
        for i in 0..=60 {
            b.push(&layer, pt(30.0 + i as f32 * 2.0, 50.5)).unwrap();
        }
        b.finish(&layer);
        let mut out = layer.clone();
        for (k, t) in b.into_tiles() {
            out.tiles.insert(k, t);
        }
        // across the stroke at x = 100: three painted bands with gaps
        let column: Vec<bool> = (20..80).map(|y| out.pixel(100, y)[3] > 0.3).collect();
        let bands = column.windows(2).filter(|w| !w[0] && w[1]).count() + usize::from(column[0]);
        assert_eq!(bands, 3, "{column:?}");
    }
}
