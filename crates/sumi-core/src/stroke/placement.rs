//! Dab spacing, emission, and symmetry chains.

use super::*;

/// One symmetry image's own chain of dabs for mixing and effect tools: the
/// paint on the brush (and a smudge's previous position) must not leak
/// between mirror images, so each image mixes on its own (SAI fixed exactly
/// this: "対称定規が有効な場合にストロークが交差した部分の濃度がおかしい").
/// Without symmetry there is one chain.
#[derive(Default)]
pub(super) struct Chain {
    /// Dabs not yet painted.
    pub(super) pending: Vec<Pending>,
    /// The paint on the brush.
    pub(super) mixer: Option<Mixer>,
    /// Scratch storage belongs to the mixing chain, keeping the main stroke
    /// builder's layout unchanged for plain tools.
    pub(super) mix_buffers: mixing::Buffers,
    pub(super) effect_previous: Option<(f32, f32)>,
}

/// A dab of a mixing tool waiting for its batch.
pub(super) struct Pending {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) pressure: f32,
    pub(super) shape: Shape,
    pub(super) grain: Option<DabGrain>,
    /// Scatter with color jitter: this dab's own color (straight RGB 0..=1).
    pub(super) color: Option<[f64; 3]>,
}

impl StrokeBuilder {
    /// Compute dab coverage using the thin-brush model (GrazySAI `docs/13-thin-brushes.md`).
    pub(super) fn sai_dab(&self, pressure: f32, diameter: f32) -> Dab {
        self.sai_dab_with(pressure, diameter, self.brush.hardness)
    }

    /// [`Self::sai_dab`] with another hardness (bristle tufts are hard).
    pub(super) fn sai_dab_with(&self, pressure: f32, diameter: f32, hardness: f32) -> Dab {
        let b = &self.brush;
        let density = b.density;
        let at = self
            .density_override
            .unwrap_or_else(|| b.density_at(pressure));
        let factor = if density > 0.0 { at / density } else { 0.0 };
        let softness = 1.0 - hardness.clamp(0.0, 1.0);
        Dab::new(DabInput {
            diameter,
            softness,
            density,
            density_factor: factor,
            density_scale: 1.0 - b.sharpness.clamp(0.0, 1.0),
            flat: softness <= 0.0 && !self.linework,
            ver1: b.ver1_density,
            amplify: b.amplify,
            amplify_by_pressure: self.mix.is_some_and(|m| m.blur),
            taper: match self.mix {
                Some(m) if m.blur && m.blend_by_pressure && m.blur_pressure > 0.0 => (1.0
                    - crate::brush::pressure_curve(pressure, m.blend_sensitivity)
                        / m.blur_pressure)
                    .max(0.0),
                _ => 0.0,
            },
        })
    }

    /// The step the dab opacity is solved for, and the distance to the next
    /// dab.
    pub(super) fn step_at(&self, pressure: f32) -> f32 {
        #[cfg(test)]
        if binary::tests::REFERENCE.get() {
            return self.reference_step_at(pressure);
        }
        let d = self.brush.diameter_at(pressure);
        if (self.brush.tool == ToolKind::Scatter || self.brush.details.image_shape)
            && let Some(sc) = &self.brush.scatter
        {
            // GrazySAI: SAI's Spacing / 100 of the brush size
            return (sc.spacing * d.max(1.0)).max(0.5);
        }
        if self.brush.tool.binary() {
            // binary dabs go to grid crossings: the path is walked finely
            return 0.25;
        }
        if self.bristle.is_some() {
            // bristle: each tuft is a line of hard dabs, a quarter tuft
            // apart. Mixing tools lay every dab on the layer, and on thick
            // tufts the edges of the overlapping dabs showed as rows of
            // beads: there the step is a tenth of the tuft, but no less
            // than the quarter step or 1 px (finer gains nothing visible).
            let hair = hair_diameter(&self.bristle_params(), d, pressure);
            let quarter = (hair * 0.25).max(0.25);
            return if self.mix.is_some() {
                (hair * 0.1).max(quarter.min(1.0))
            } else {
                quarter
            };
        }
        self.circle_step(pressure, d, None)
    }

    fn circle_step(&self, pressure: f32, d: f32, ready: Option<&Dab>) -> f32 {
        let step = if self.brush.spacing > 0.0 {
            self.brush.spacing * d.max(1.0)
        } else {
            // The emitter already has the profile for this exact diameter and
            // pressure. Path walking also asks for spacing between emissions.
            let built;
            let dab = match ready {
                Some(dab) => dab,
                None => {
                    built = self.sai_dab(pressure, d);
                    &built
                }
            };
            let softness = 1.0 - self.brush.hardness.clamp(0.0, 1.0);
            step_factor(dab.step_diameter, softness) * dab.step_size
        };
        // SAI 2 links dabs only for the hardest regular circle.
        // Sumi approximation (unconfirmed): limit the scallop depth of adjacent
        // circles to about 1/8 px. Opacity uses this same step.
        if self.brush.details.flatten && self.brush.shape.is_none() && self.brush.hardness == 1.0 {
            step.min((d * 0.5).sqrt().max(0.5)).max(0.05)
        } else {
            step.max(0.05)
        }
    }

    pub(super) fn dab(&mut self, p: StrokePoint) {
        #[cfg(test)]
        if binary::tests::REFERENCE.get() {
            return self.reference_dab(p);
        }
        let diameter = self.brush.diameter_at(p.pressure);
        let density = self
            .density_override
            .unwrap_or_else(|| self.brush.density_at(p.pressure))
            .min(1.0);
        if density <= 0.0 || diameter <= 0.05 {
            return;
        }
        if self.brush.tool.binary() {
            let Some((x, y, r)) = self.binary_point(f64::from(p.x), f64::from(p.y), diameter)
            else {
                return;
            };
            let dab = self.sai_dab(p.pressure, diameter);
            let shape = Shape {
                binary: Some(r),
                ..Shape::new(dab, 1.0)
            };
            self.emit(StrokePoint { x, y, ..p }, shape, diameter, density, false);
            return;
        }
        if let Some(tufts) = self.bristle.clone() {
            self.bristle_dab(p, &tufts, diameter, density);
            return;
        }
        if (self.brush.tool == ToolKind::Scatter || self.brush.details.image_shape)
            && let Some(sc) = self.brush.scatter.as_deref().cloned()
        {
            self.scatter_dab(p, sc, diameter, density);
            return;
        }
        let dab = self.sai_dab(p.pressure, diameter);
        let opacity = dab.opacity(self.circle_step(p.pressure, diameter, Some(&dab)));
        self.emit(p, Shape::new(dab, opacity), diameter, density, true);
    }

    /// One dab into the stroke: at every symmetry image, into the hard mask
    /// and the queue (plain tools) or its image chain (mixing / effect).
    pub(super) fn emit(
        &mut self,
        p: StrokePoint,
        shape: Shape,
        diameter: f32,
        density: f32,
        grain: bool,
    ) {
        self.emit_colored(p, shape, diameter, density, grain, None);
    }

    pub(super) fn emit_colored(
        &mut self,
        p: StrokePoint,
        shape: Shape,
        diameter: f32,
        density: f32,
        grain: bool,
        color: Option<[f64; 3]>,
    ) {
        // no allocation without symmetry: bristles emit many small dabs
        let (owned, one);
        let images: &[Image] = match &self.symmetry {
            Some(s) => {
                owned = s.images(p.x, p.y);
                &owned
            }
            None => {
                one = [Image {
                    x: p.x,
                    y: p.y,
                    rotation: 0.0,
                    flipped: false,
                }];
                &one
            }
        };
        if self.chains.len() < images.len() {
            self.chains.resize_with(images.len(), Chain::default);
        }
        let chained = self.mix.is_some() || self.is_effect() || self.is_scatter();
        for (chain, image) in self.chains.iter_mut().zip(images) {
            let shape = shape.for_image(image);
            let q = StrokePoint {
                x: image.x,
                y: image.y,
                ..p
            };
            // The hard mask right away: SAI builds it from a window of dabs
            // around the batch, including the following ones, so every known
            // dab is already in it.
            add_to_hard_mask(&mut self.hard_mask, q.x, q.y, &shape, self.clip);
            let grain = self.grain.as_mut().filter(|_| grain).and_then(|g| {
                g.dab(
                    &self.brush,
                    q.x,
                    q.y,
                    q.pressure,
                    diameter,
                    shape.outer() + 1.0,
                )
            });
            if chained {
                chain.pending.push(Pending {
                    x: q.x,
                    y: q.y,
                    pressure: q.pressure,
                    shape,
                    grain,
                    color,
                });
            } else if let Some(d) = Placed::new(q, shape, self.clip, grain, density) {
                self.queued.push(d);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::pt;
    use super::*;

    impl StrokeBuilder {
        pub(super) fn reference_step_at(&self, pressure: f32) -> f32 {
            let d = self.brush.diameter_at(pressure);
            if (self.brush.tool == ToolKind::Scatter || self.brush.details.image_shape)
                && let Some(sc) = &self.brush.scatter
            {
                // GrazySAI: SAI's Spacing / 100 of the brush size
                return (sc.spacing * d.max(1.0)).max(0.5);
            }
            if self.brush.tool.binary() {
                // binary dabs go to grid crossings: the path is walked finely
                return 0.25;
            }
            if self.bristle.is_some() {
                // bristle: each tuft is a line of hard dabs, a quarter tuft
                // apart. Mixing tools lay every dab on the layer, and on thick
                // tufts the edges of the overlapping dabs showed as rows of
                // beads: there the step is a tenth of the tuft, but no less
                // than the quarter step or 1 px (finer gains nothing visible).
                let hair = hair_diameter(&self.bristle_params(), d, pressure);
                let quarter = (hair * 0.25).max(0.25);
                return if self.mix.is_some() {
                    (hair * 0.1).max(quarter.min(1.0))
                } else {
                    quarter
                };
            }
            let step = if self.brush.spacing > 0.0 {
                self.brush.spacing * d.max(1.0)
            } else {
                let dab = self.sai_dab(pressure, d);
                let softness = 1.0 - self.brush.hardness.clamp(0.0, 1.0);
                step_factor(dab.step_diameter, softness) * dab.step_size
            };
            // SAI 2 links dabs only for the hardest regular circle.
            // Sumi approximation (unconfirmed): limit the scallop depth of adjacent
            // circles to about 1/8 px. Opacity uses this same step.
            if self.brush.details.flatten
                && self.brush.shape.is_none()
                && self.brush.hardness == 1.0
            {
                step.min((d * 0.5).sqrt().max(0.5)).max(0.05)
            } else {
                step.max(0.05)
            }
        }

        pub(super) fn reference_dab(&mut self, p: StrokePoint) {
            let diameter = self.brush.diameter_at(p.pressure);
            let density = self
                .density_override
                .unwrap_or_else(|| self.brush.density_at(p.pressure))
                .min(1.0);
            if density <= 0.0 || diameter <= 0.05 {
                return;
            }
            if self.brush.tool.binary() {
                let Some((x, y, r)) = self.binary_point(f64::from(p.x), f64::from(p.y), diameter)
                else {
                    return;
                };
                let dab = self.sai_dab(p.pressure, diameter);
                let shape = Shape {
                    binary: Some(r),
                    ..Shape::new(dab, 1.0)
                };
                self.emit(StrokePoint { x, y, ..p }, shape, diameter, density, false);
                return;
            }
            if let Some(tufts) = self.bristle.clone() {
                self.bristle_dab(p, &tufts, diameter, density);
                return;
            }
            if (self.brush.tool == ToolKind::Scatter || self.brush.details.image_shape)
                && let Some(sc) = self.brush.scatter.as_deref().cloned()
            {
                self.scatter_dab(p, sc, diameter, density);
                return;
            }
            let dab = self.sai_dab(p.pressure, diameter);
            let opacity = dab.opacity(self.reference_step_at(p.pressure));
            self.emit(p, Shape::new(dab, opacity), diameter, density, true);
        }
    }

    /// Paint with a symmetry through the full builder path.
    fn paint_sym(layer: &mut Layer, brush: &BrushParams, pts: &[StrokePoint], symmetry: Symmetry) {
        let tiles = match render_target(
            layer,
            brush,
            pts,
            (100, 100),
            Arc::new(Mask::new()),
            Target::Pixels,
            Some(symmetry),
        )
        .unwrap()
        {
            Rendered::Pixels(t) => t,
            Rendered::Mask(_) => unreachable!(),
        };
        for (k, t) in tiles {
            layer.tiles.insert(k, t);
        }
    }

    #[test]
    fn line_symmetry_mirrors_plain_and_mixing_strokes() {
        // vertical axis at x = 50
        let sym = Symmetry::Line {
            center: [50.0, 50.0],
            angle: std::f32::consts::FRAC_PI_2,
        };
        for tool in [ToolKind::Pencil, ToolKind::Brush] {
            let brush = BrushParams {
                size: 6.0,
                density: 0.8,
                ..tool.preset()
            };
            let mut layer = Layer::new(1, "t");
            paint_sym(&mut layer, &brush, &[pt(10.0, 20.5), pt(30.0, 60.5)], sym);
            for (x, y) in [(10, 20), (20, 40), (29, 59)] {
                let a = layer.pixel(x, y)[3];
                let b = layer.pixel(99 - x, y)[3];
                assert!(a > 0.3, "{tool:?}: nothing at ({x}, {y})");
                assert!(
                    (a - b).abs() < 0.02,
                    "{tool:?}: ({x}, {y}) {a} vs mirror {b}"
                );
            }
            // nothing on the far side away from both strokes
            assert_eq!(layer.pixel(50, 90)[3], 0.0);
        }
    }

    #[test]
    fn point_symmetry_makes_rotated_copies() {
        let sym = Symmetry::Point {
            center: [50.0, 50.0],
            angle: 0.0,
            divisions: 4,
            mirror: false,
        };
        let brush = BrushParams {
            size: 6.0,
            ..Default::default()
        };
        let mut layer = Layer::new(1, "t");
        paint_sym(&mut layer, &brush, &[pt(70.0, 50.5), pt(85.0, 50.5)], sym);
        // the stroke to the right of the center, and its copies below, left
        // and above
        for (x, y) in [(78, 50), (50, 78), (21, 50), (50, 21)] {
            assert!(layer.pixel(x, y)[3] > 0.5, "no copy at ({x}, {y})");
        }
    }
}
