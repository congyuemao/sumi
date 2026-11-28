//! Dab geometry and coverage.

use super::*;

/// A dab as SAI models it, with its solved opacity.
#[derive(Clone)]
pub(super) struct Shape {
    pub(super) dab: Dab,
    pub(super) opacity: f32,
    /// Binary tools: a circle of this radius without antialiasing (a pixel
    /// is painted when its center is inside); `dab` is then unused.
    pub(super) binary: Option<f32>,
    /// Scatter: a rotated, squashed picture instead of the round dab.
    pub(super) stamp: Option<StampDab>,
    pub(super) circle: Option<ScatterCircle>,
    /// Inverse ruler transform for sampling a directional symmetry copy.
    pub(super) image_axes: Option<([f32; 2], [f32; 2])>,
}

/// Compute the circular edge in unscaled stamp coordinates.
#[derive(Clone)]
pub(super) struct ScatterCircle {
    inner: f32,
    inv_edge: f32,
    outer: f32,
    cos: f32,
    sin: f32,
    ratio: f32,
}

impl ScatterCircle {
    fn coverage(&self, distance: f64) -> f32 {
        // Square the smoothstep value, then truncate to the 14-bit grid.
        let t =
            (1.0 - (distance - f64::from(self.inner)).max(0.0) * f64::from(self.inv_edge)).max(0.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        (smooth * smooth * 16384.0) as u32 as f32 / 16384.0
    }
}

/// A picture dab of the scatter tool.
#[derive(Clone)]
pub(super) struct StampDab {
    pub(super) stamp: Arc<Stamp>,
    /// Half of the larger side, canvas px.
    pub(super) radius: f32,
    pub(super) cos: f32,
    pub(super) sin: f32,
    /// Squash of the second axis (1 = as drawn).
    pub(super) ratio: f32,
    pub(super) area_filter: bool,
}

/// The coverage of pixel (`x`, `y`) for a dab centred at (`px`, `py`) whose
/// blot uses SAI 2's soft kernel (清晰洇染 off). Evaluate the sharp kernel's
/// blot formula with the centre on the pixel grid at `floor(c) + 0.5`, then
/// resample bilinearly at the true centre. Pixel `x` reads the grid result
/// at `x + floor(c) + 0.5 − c`. Apply the brush texture after the shift, on
/// the true pixel. `edge(i, j, cx, cy)` is the dab's edge coverage at pixel
/// (`i`, `j`), offset (`cx`, `cy`) from the centre.
pub(super) fn soft_blot(
    g: &DabGrain,
    (px, py): (f32, f32),
    x: i32,
    y: i32,
    edge: impl Fn(i32, i32, f32, f32) -> f32,
) -> f32 {
    let (sx, sy) = (px.floor() + 0.5, py.floor() + 0.5);
    let (u, v) = (x as f32 + sx - px, y as f32 + sy - py);
    let (i0, j0) = (u.floor() as i32, v.floor() as i32);
    let (fx, fy) = (u - i0 as f32, v - j0 as f32);
    let grid = |i: i32, j: i32| {
        let (cx, cy) = (i as f32 + 0.5 - sx, j as f32 + 0.5 - sy);
        g.apply_blot(edge(i, j, cx, cy), i, j)
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let top = lerp(grid(i0, j0), grid(i0 + 1, j0), fx);
    let bottom = lerp(grid(i0, j0 + 1), grid(i0 + 1, j0 + 1), fx);
    g.apply_texture(lerp(top, bottom, fy), x, y)
}

impl Shape {
    pub(super) fn new(dab: Dab, opacity: f32) -> Self {
        Shape {
            dab,
            opacity,
            binary: None,
            stamp: None,
            circle: None,
            image_axes: None,
        }
    }

    pub(super) fn for_image(&self, image: &Image) -> Self {
        let mut shape = self.clone();
        if (self.circle.is_some() || self.stamp.is_some())
            && (image.rotation != 0.0 || image.flipped)
        {
            let (s, c) = image.rotation.sin_cos();
            shape.image_axes = Some(([c, s], if image.flipped { [s, -c] } else { [-s, c] }));
        }
        shape
    }

    pub(super) fn scatter_circle(
        dab: Dab,
        opacity: f32,
        diameter: f32,
        hardness: u8,
        angle: f32,
        ratio: f32,
    ) -> Self {
        let d = f64::from(diameter).max(1.0);
        let r = (d + 1.0) * 0.5;
        let h = f64::from(hardness) * 0.01;
        let q = 1.5 * r * (1.0 - h);
        // The scatter tool uses a fixed 1 in the minimum edge width.
        let edge = q.max(1.0 + 0.6 + 0.4 * (d - 1.0).clamp(0.0, 1.0));
        let inner = (q + h * r - edge).max(0.0);
        Self {
            circle: Some(ScatterCircle {
                inner: inner as f32,
                inv_edge: (1.0 / edge) as f32,
                outer: (inner + edge) as f32,
                cos: angle.cos(),
                sin: angle.sin(),
                ratio: ratio.clamp(0.01, 1.0),
            }),
            ..Self::new(dab, opacity * diameter.min(1.0))
        }
    }

    pub(super) fn outer(&self) -> f32 {
        if let Some(c) = &self.circle {
            return c.outer;
        }
        if let Some(s) = &self.stamp {
            return Stamp::reach(s.radius);
        }
        match self.binary {
            Some(r) => r,
            None => self.dab.outer(),
        }
    }

    /// Coverage at offset (`cx`, `cy`) from the dab centre (`d2` its square
    /// distance): pictures depend on the direction, round dabs do not.
    pub(super) fn coverage_at(&self, cx: f32, cy: f32, d2: f32) -> f32 {
        let (cx, cy) = match self.image_axes {
            Some(([a, b], [c, d])) => (a * cx + b * cy, c * cx + d * cy),
            None => (cx, cy),
        };
        if let Some(c) = &self.circle {
            let u = cx * c.cos + cy * c.sin;
            let v = (-cx * c.sin + cy * c.cos) / c.ratio;
            let distance = (f64::from(u).powi(2) + f64::from(v).powi(2)).sqrt();
            return c.coverage(distance);
        }
        match &self.stamp {
            Some(s) if s.area_filter => {
                let k = s.stamp.width.max(s.stamp.height) as f32 / (2.0 * s.radius);
                let u = (cx * s.cos + cy * s.sin) * k + s.stamp.width as f32 * 0.5;
                let v = (-cx * s.sin + cy * s.cos) * k / s.ratio + s.stamp.height as f32 * 0.5;
                let w = k * (s.cos.abs() + s.sin.abs());
                s.stamp.area_sample([u, v], [w, w / s.ratio])
            }
            Some(s) => s.stamp.coverage_at(cx, cy, s.radius, s.cos, s.sin, s.ratio),
            None => self.coverage(d2.sqrt()),
        }
    }

    /// Stroke-mask shape of the hardest step from 20 px.
    pub(super) fn mask(&self) -> Option<(f32, f32, f32)> {
        if self.binary.is_some() || self.stamp.is_some() || self.circle.is_some() {
            return None;
        }
        self.dab.mask
    }

    pub(super) fn coverage(&self, dist: f32) -> f32 {
        if let Some(c) = &self.circle {
            return c.coverage(f64::from(dist));
        }
        if self.stamp.is_some() {
            return 1.0; // not round: see `coverage_at`
        }
        match self.binary {
            Some(r) => f32::from(u8::from(dist <= r)),
            None => self.dab.coverage(dist),
        }
    }

    /// Squared radius inside which coverage is constant (`coverage(0)`): no
    /// square root needed there — for a big brush that is most of the dab.
    pub(super) fn flat_r2(&self) -> f32 {
        if let Some(c) = &self.circle {
            return (c.inner * c.ratio - 1e-3).max(0.0).powi(2);
        }
        if self.stamp.is_some() {
            return -1.0;
        }
        if let Some(r) = self.binary {
            return r * r;
        }
        // a little smaller, so rounding of the square never reaches the edge
        let r = (self.dab.inner_radius() - 1e-3).max(0.0);
        r * r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SAI 2's blot coverage over a flat texture.
    fn blot(edge: f32, t: f32, [a, b, c]: [f32; 3]) -> f32 {
        (edge * b - t * a - c).clamp(0.0, 1.0)
    }

    /// SAI's radial edge: 1 inside radius 3, falling to 0 over 2 px.
    fn ramp(cx: f32, cy: f32) -> f32 {
        let d = (cx * cx + cy * cy).sqrt();
        (1.0 - (d - 3.0).max(0.0) * 0.5).max(0.0)
    }

    const ABC: [f32; 3] = [0.004, 2.5, 0.4];

    #[test]
    fn soft_blot_on_a_pixel_centre_equals_the_sharp_kernel() {
        let g = DabGrain::flat_blot(90, ABC, true);
        for x in 5..16 {
            let soft = soft_blot(&g, (10.5, 10.5), x, 12, |_, _, cx, cy| ramp(cx, cy));
            let sharp = blot(ramp(x as f32 + 0.5 - 10.5, 12.5 - 10.5), 90.0, ABC);
            assert!((soft - sharp).abs() < 1e-6, "x = {x}: {soft} vs {sharp}");
        }
    }

    #[test]
    fn soft_blot_reads_the_grid_result_shifted_to_the_true_centre() {
        // centre (10.0, 10.5): the grid result is worked out around 10.5 and
        // pixel x reads it at x + 0.5, half way between grid pixels x and x+1
        let g = DabGrain::flat_blot(30, ABC, true);
        for x in 4..17 {
            let soft = soft_blot(&g, (10.0, 10.5), x, 11, |_, _, cx, cy| ramp(cx, cy));
            let grid = |i: i32| blot(ramp(i as f32 + 0.5 - 10.5, 11.5 - 10.5), 30.0, ABC);
            let want = 0.5 * (grid(x) + grid(x + 1));
            assert!((soft - want).abs() < 1e-6, "x = {x}: {soft} vs {want}");
        }
        // a quarter pixel up and left: weights 3/4 and 1/4 on both axes
        let soft = soft_blot(&g, (10.25, 10.25), 12, 9, |_, _, cx, cy| ramp(cx, cy));
        let grid = |i: i32, j: i32| {
            blot(
                ramp(i as f32 + 0.5 - 10.5, j as f32 + 0.5 - 10.5),
                30.0,
                ABC,
            )
        };
        let want = 0.75 * (0.75 * grid(12, 9) + 0.25 * grid(13, 9))
            + 0.25 * (0.75 * grid(12, 10) + 0.25 * grid(13, 10));
        assert!((soft - want).abs() < 1e-6, "{soft} vs {want}");
    }
}
