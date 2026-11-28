//! Scatter dab placement and painting.

use super::*;

impl StrokeBuilder {
    /// The scatter tool paints its pictures straight onto the layer, each
    /// in its own color (not on a layer mask or the selection: there it
    /// lays round dabs like a plain tool).
    pub(super) fn is_scatter(&self) -> bool {
        self.brush.tool == ToolKind::Scatter && self.mask_target.is_none()
    }

    /// The copies of one scatter step (GrazySAI `scatter_dab`): offsets,
    /// sizes, angles and colors from the deterministic model in
    /// [`crate::scatter`], so a replayed stroke gives the same pixels.
    pub(super) fn scatter_dab(
        &mut self,
        p: StrokePoint,
        mut sc: ScatterParams,
        diameter: f32,
        density: f32,
    ) {
        let n = self.dab_count;
        self.dab_count += 1;
        let seed = *self
            .scatter_seed
            .get_or_insert_with(|| u64::from(p.x.to_bits()) << 32 | u64::from(p.y.to_bits()));
        let base = if sc.absolute_size {
            self.brush.size
        } else {
            diameter
        };
        // In mode 2, channel 5 controls only the stamp angle. Scatter positions
        // still use the travel heading.
        let tip_direction = match sc.angle_control {
            AngleControl::Direction => p.tip_angle,
            _ => None,
        };
        if let Some(degrees) = tip_direction {
            sc.angle += (degrees % 360.0).to_radians();
            sc.angle_control = AngleControl::None;
        }
        let fg = self.brush.color.0;
        let jitter = sc.has_color_jitter();
        let stamp = if self.is_scatter() || self.brush.details.image_shape {
            self.stamp.clone()
        } else {
            None
        };
        let circle_hardness = self
            .brush
            .details
            .scatter_hardness
            .filter(|_| self.is_scatter() && stamp.is_none());
        for f in sc.shapes(seed, n, base, self.heading) {
            let d = base * sc.scaling.clamp(0.01, 10.0) * f.size;
            if d <= 0.0 || (d <= 0.05 && circle_hardness.is_none()) {
                continue;
            }
            let (mut x, mut y) = (p.x + f.dx, p.y + f.dy);
            if sc.int_position {
                (x, y) = (x.floor() + 0.5, y.floor() + 0.5);
            }
            let dab = self.sai_dab(p.pressure, d);
            let shape = match &stamp {
                Some(st) => {
                    // Preserve the scatter tool's historical angle for replay.
                    let a = if tip_direction.is_none()
                        && !self.brush.details.image_shape
                        && !self.brush.details.scatter_placement
                    {
                        let turn = if sc.angle_control == AngleControl::Auto {
                            self.heading
                        } else {
                            0.0
                        };
                        sc.angle + f.angle + turn
                    } else {
                        f.angle
                    };
                    let radius = (d / 2.0).max(0.5);
                    let reduction = st.width.max(st.height) as f32 / (2.0 * radius);
                    let source = if sc.high_quality && reduction >= 4.0 {
                        let level = (reduction.log2().floor() as usize).saturating_sub(2);
                        self.stamp_mips.get(level).unwrap_or(st)
                    } else {
                        st
                    };
                    Shape {
                        stamp: Some(StampDab {
                            stamp: Arc::clone(source),
                            radius,
                            area_filter: sc.high_quality && reduction > 1.0,
                            cos: a.cos(),
                            sin: a.sin(),
                            ratio: f.ratio.clamp(0.01, 100.0),
                        }),
                        // the picture is the coverage; density is its opacity
                        ..Shape::new(
                            dab,
                            if self.brush.details.image_shape {
                                density * self.brush.details.image_density
                            } else {
                                density
                            },
                        )
                    }
                }
                None if let Some(hardness) = circle_hardness => {
                    Shape::scatter_circle(dab, density, d, hardness, f.angle, f.ratio)
                }
                None => {
                    let opacity = dab.opacity(self.step_at(p.pressure));
                    Shape::new(dab, opacity)
                }
            };
            let color = jitter.then(|| {
                let bg = self.brush.details.background.map_or(fg, |c| c.0);
                sc.color(
                    fg,
                    bg,
                    if self.brush.details.scatter_placement && !sc.each_shape {
                        seed
                    } else {
                        f.color_seed
                    },
                )
                .map(|c| f64::from(c) / 255.0)
            });
            let q = StrokePoint { x, y, ..p };
            self.emit_colored(q, shape, d, density, true, color);
        }
    }

    /// Lay the scatter tool's pending pictures onto the working tiles, each
    /// with its own color (or the brush color), over what is there.
    pub(super) fn paint_scatter(&mut self, layer: &Layer) {
        let rgb = self.brush.color.to_f32().map(f64::from);
        let clip = self.clip;
        let sel = self.selection.as_deref();
        let mut canvas = Canvas {
            base: layer,
            tiles: &mut self.tiles,
        };
        for chain in &mut self.chains {
            for d in std::mem::take(&mut chain.pending) {
                let c = d.color.unwrap_or(rgb);
                let mut changed = HashSet::new();
                lay_batch(
                    &mut canvas,
                    std::slice::from_ref(&d),
                    &self.hard_mask,
                    [c[0], c[1], c[2], 1.0],
                    None,
                    clip,
                    sel,
                    &mut changed,
                );
                self.dirty.extend(changed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radial_symmetry_rotates_pictureless_scatter() {
        let mut brush = ToolKind::Scatter.basic_preset();
        brush.size = 16.0;
        brush.scatter = Some(Box::new(ScatterParams {
            angle_control: AngleControl::None,
            ratio: 0.25,
            ..Default::default()
        }));
        let mut layer = Layer::new(1, "scatter");
        let mut builder = StrokeBuilder::new(brush, 64, 64)
            .unwrap()
            .with_symmetry(Some(Symmetry::Point {
                center: [32.5, 32.5],
                angle: 0.0,
                divisions: 4,
                mirror: false,
            }));
        builder.grain_ready = true;
        builder
            .push(&layer, super::super::tests::pt(48.5, 32.5))
            .unwrap();
        builder.finish(&layer);
        layer.tiles = builder.into_tiles();
        let original = layer.pixel(52, 32)[3];
        assert!(original > 0.5);
        assert_eq!(
            layer.pixel(32, 52)[3],
            original,
            "quarter-turn copy lost its long axis"
        );
    }

    #[test]
    fn legacy_fixed_scatter_ignores_tip_channel() {
        let mut brush: BrushParams = serde_json::from_str(
            r#"{"tool":"scatter","size":16,"scatter":{"angle_control":"none","angle":0.7853982}}"#,
        )
        .unwrap();
        brush.size_by_pressure = false;
        let stamp = Arc::new(Stamp {
            width: 2,
            height: 2,
            alpha: vec![255, 0, 0, 0],
        });
        let draw = |angle| {
            let layer = Layer::new(1, "scatter");
            let mut builder = StrokeBuilder::new(brush.clone(), 64, 64).unwrap();
            builder.grain_ready = true;
            builder.stamp = Some(stamp.clone());
            let p = StrokePoint {
                tip_angle: angle,
                ..super::super::tests::pt(32.5, 32.5)
            };
            builder.push(&layer, p).unwrap();
            builder.finish(&layer);
            builder.into_tiles()
        };
        assert!(
            draw(None) == draw(Some(0.0)),
            "a fixed stamp rotated when tip_angle appeared"
        );
    }

    #[test]
    fn mirrored_scatter_picture_reflects_its_asymmetric_ink() {
        let mut builder = StrokeBuilder::new(ToolKind::Scatter.basic_preset(), 64, 64)
            .unwrap()
            .with_symmetry(Some(Symmetry::Line {
                center: [32.5, 32.5],
                angle: 0.0,
            }));
        builder.stamp = Some(Arc::new(Stamp {
            width: 2,
            height: 2,
            alpha: vec![255, 0, 0, 0],
        }));
        builder.scatter_dab(
            super::super::tests::pt(32.5, 16.5),
            ScatterParams::default(),
            16.0,
            1.0,
        );
        let sample = |index: usize, y: f32| {
            builder.chains[index].pending[0]
                .shape
                .coverage_at(-4.0, y, 32.0)
        };
        assert!(sample(0, -4.0) > sample(0, 4.0));
        assert_eq!(sample(0, -4.0), sample(1, 4.0));
        assert_eq!(sample(0, 4.0), sample(1, -4.0));
    }

    #[test]
    fn scatter_circle_edge_and_legacy_fallback() {
        let p = super::super::tests::pt(20.5, 20.5);
        let old: BrushParams = serde_json::from_str(r#"{"tool":"scatter","scatter":{}}"#).unwrap();
        assert_eq!(old.details.scatter_hardness, None);
        let shape = |h, picture| {
            let mut brush = old.clone();
            brush.details.scatter_hardness = h;
            let mut builder = StrokeBuilder::new(brush, 64, 64).unwrap();
            if picture {
                builder.stamp = Some(Arc::new(Stamp {
                    width: 1,
                    height: 1,
                    alpha: vec![180],
                }));
            }
            builder.scatter_dab(p, ScatterParams::default(), 19.0, 1.0);
            builder.chains[0].pending.pop().unwrap().shape
        };
        let sample = |s: &Shape, x: f32| s.coverage_at(x, 0.0, x * x);
        let hard = shape(Some(100), false);
        assert_eq!(
            (hard.outer(), sample(&hard, 8.0), sample(&hard, 9.0)),
            (10.0, 1.0, 0.25)
        );
        let soft = shape(Some(0), false);
        assert_eq!(soft.outer(), 15.0);
        assert!(sample(&soft, 12.0) > 0.0 && sample(&hard, 12.0) == 0.0);
        let legacy = shape(None, false);
        let soft_picture = shape(Some(0), true);
        let hard_picture = shape(Some(100), true);
        for x in 0..20 {
            assert_eq!(sample(&legacy, x as f32), legacy.dab.coverage(x as f32));
            assert_eq!(
                sample(&soft_picture, x as f32),
                sample(&hard_picture, x as f32)
            );
        }
    }

    #[test]
    fn scatter_circle_below_one_pixel_scales_opacity() {
        let p = super::super::tests::pt(20.5, 20.5);
        let brush = ToolKind::Scatter.basic_preset();
        let mut builder = StrokeBuilder::new(brush, 64, 64).unwrap();
        builder.scatter_dab(p, ScatterParams::default(), 0.02, 0.5);
        let dot = builder.chains[0].pending.pop().unwrap().shape;
        assert_eq!(dot.outer(), 1.6);
        assert_eq!(dot.opacity, 0.01);
    }

    fn pixels(tool: ToolKind, sc: ScatterParams, points: &[StrokePoint]) -> Vec<[u16; 4]> {
        let layer = Layer::new(1, "test");
        let mut brush = BrushParams {
            size: 12.0,
            scatter: Some(Box::new(sc)),
            ..tool.preset()
        };
        brush.details.image_shape = tool == ToolKind::Pencil;
        brush.details.scatter_placement = tool == ToolKind::Scatter;
        let mut builder = StrokeBuilder::new(brush, 64, 64).unwrap();
        builder.grain_ready = true;
        builder.stamp = Some(Arc::new(Stamp {
            width: 2,
            height: 2,
            alpha: vec![255, 0, 0, 0],
        }));
        for &point in points {
            builder.push(&layer, point).unwrap();
        }
        builder.finish(&layer);
        builder.tiles()[&(0, 0)].raw().to_vec()
    }

    #[test]
    fn picture_and_scatter_add_tip_to_fixed_angle_and_jitter() {
        let points: Vec<StrokePoint> = serde_json::from_str(
            r#"[{"x":20.5,"y":14.5,"tip_angle":45},{"x":20.5,"y":38.5,"tip_angle":45}]"#,
        )
        .unwrap();
        for tool in [ToolKind::Pencil, ToolKind::Scatter] {
            let render = |angle_control, angle, points: &[StrokePoint]| {
                pixels(
                    tool,
                    ScatterParams {
                        angle_control,
                        angle,
                        angle_jitter: 0.2,
                        scattering: 0.22,
                        count: 3,
                        spacing: 1.0,
                        ..Default::default()
                    },
                    points,
                )
            };
            use std::f32::consts::FRAC_PI_4;
            // The stamp angle is the fixed angle + channel 5 + (2u−1)π × jitter. Holding
            // the seed and travel heading also keeps the offsets identical.
            let expected = render(AngleControl::None, FRAC_PI_4 + 0.25, &points);
            assert!(render(AngleControl::Direction, 0.25, &points) == expected);
            assert!(render(AngleControl::Auto, 0.25, &points) != expected);

            let mut turning = points.clone();
            turning[0].tip_angle = Some(350.);
            turning[1].tip_angle = Some(10.);
            let actual = render(AngleControl::Direction, 0.25, &turning);
            let middle = render(AngleControl::None, 0.25, &turning);
            // The centre dab is at y=26.5, halfway along the short arc.
            let rows = (24 * TILE)..(29 * TILE);
            assert!(middle[rows.clone()].iter().any(|p| p[3] != 0));
            assert_eq!(actual[rows.clone()], middle[rows]);
        }
    }

    #[test]
    fn old_picture_and_scatter_points_replay_the_original_direction_pixels() {
        let points: Vec<StrokePoint> =
            serde_json::from_str(r#"[{"x":18.5,"y":14.5},{"x":18.5,"y":38.5}]"#).unwrap();
        for tool in [ToolKind::Pencil, ToolKind::Scatter] {
            let pixels = |angle_control| {
                pixels(
                    tool,
                    ScatterParams {
                        angle_control,
                        spacing: 1.0,
                        ..Default::default()
                    },
                    &points,
                )
            };
            // Sumi historically used the stroke heading for mode 2 on pictures.
            let expected = pixels(AngleControl::Auto);
            let hash = expected
                .iter()
                .flatten()
                .fold(0xcbf2_9ce4_8422_2325u64, |h, &v| {
                    v.to_le_bytes().into_iter().fold(h, |h, byte| {
                        (h ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
                    })
                });
            assert_eq!(hash, 0xbbf9_78ed_d682_45c5, "{tool:?} pre-tilt u16 tile");
            assert!(pixels(AngleControl::None) != expected, "{tool:?}");
            assert!(pixels(AngleControl::Direction) == expected, "{tool:?}");
        }
    }
}
