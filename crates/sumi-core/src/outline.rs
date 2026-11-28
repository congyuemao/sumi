//! Euclidean outline coverage, independent of layers and compositing.

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    Inside,
    Center,
    Outside,
}

/// Coverage (0..=1 per pixel, row-major, `width * height` values) of an outline band
/// `band` pixels wide along the edge of the region where `alpha` (0..=1, row-major) is
/// at least one half.
///
/// The separable Felzenszwalb-Huttenlocher transform finds the exact Euclidean
/// distance to the nearest opposite-class pixel centre. We subtract that seed's
/// `abs(alpha - 0.5)` to approximate its edge position. For a fractional pixel
/// immediately adjacent (including diagonally) to the other class, its own
/// `abs(alpha - 0.5)` instead estimates distance. Thus binary edges lie halfway
/// between centres, and an edge pixel with alpha 0.75 lies 0.25 pixels inside.
/// This assumes a one-pixel alpha ramp; it is not an exact contour reconstruction
/// for blurred masks or diagonal edges. Equal-distance seeds use scan order.
///
/// Coverage is the overlap of `[s - 0.5, s + 0.5]` with the signed-distance band,
/// giving a one-pixel linear ramp at each end, also for fractional band widths.
/// With the border disabled, clamping the image outside its bounds cannot add
/// a closer opposite-class seed, so only seeds within the image are necessary.
/// With it enabled, the canvas rectangle supplies additional transparent edges.
///
/// # Panics
/// Panics with a length-mismatch assertion if dimensions overflow or do not match
/// the alpha slice. Invalid band widths return zero coverage.
pub fn outline_coverage(
    alpha: &[f32],
    width: usize,
    height: usize,
    band: f32,
    position: Position,
    canvas_border: bool,
) -> Vec<f32> {
    assert_eq!(
        width.checked_mul(height),
        Some(alpha.len()),
        "outline alpha length must equal width * height (without overflow)"
    );
    let mut coverage = vec![0.0; alpha.len()];
    if alpha.is_empty() || !band.is_finite() || band <= 0.0 {
        return coverage;
    }
    let inside_count = alpha.iter().filter(|&&a| a >= 0.5).count();
    if inside_count == 0 || (inside_count == alpha.len() && !canvas_border) {
        return coverage;
    }
    let limits = match position {
        Position::Inside => (-band, 0.0),
        Position::Center => (-band * 0.5, band * 0.5),
        Position::Outside => (0.0, band),
    };
    if inside_count == alpha.len() {
        for (i, value) in coverage.iter_mut().enumerate() {
            let d = border_distance(i % width, i / width, width, height);
            let d = refine(d + 0.5, 0.5, alpha[i]).min(d);
            *value = band_coverage(-d, limits);
        }
        return coverage;
    }

    let mut distance = vec![0.0; alpha.len()];
    let mut offset = vec![0.0; alpha.len()];
    let mut scratch = Transform::new(width.max(height));
    // Tiled transposition avoids repeatedly walking thousands of distant pages
    // for each column; both EDT passes then operate on contiguous slices.
    let mut transposed_distance = vec![0.0; alpha.len()];
    let mut transposed_offset = vec![0.0; alpha.len()];
    for target_inside in [false, true] {
        let extent = if target_inside { -limits.0 } else { limits.1 };
        // Beyond this bound neither a half-pixel seed refinement nor the AA
        // ramp can reach the band. Keep diagonal fractional neighbours eligible.
        let cutoff_squared = ((extent + 1.0) * (extent + 1.0)).max(2.0);
        for y in 0..height {
            let start = y * width;
            binary_row(
                &alpha[start..start + width],
                target_inside,
                &mut distance[start..start + width],
                &mut offset[start..start + width],
            );
        }
        transpose(&distance, &mut transposed_distance, width, height);
        transpose(&offset, &mut transposed_offset, width, height);
        for x in 0..width {
            let range = x * height..(x + 1) * height;
            scratch.input[..height].copy_from_slice(&transposed_distance[range.clone()]);
            scratch.offset[..height].copy_from_slice(&transposed_offset[range.clone()]);
            scratch.run(
                &mut transposed_distance[range.clone()],
                &mut transposed_offset[range],
            );
        }
        // Read the transposed result in tiles while producing row-major coverage,
        // avoiding two full-image copies back to the original orientation.
        for top in (0..height).step_by(16) {
            for left in (0..width).step_by(16) {
                for y in top..height.min(top + 16) {
                    for x in left..width.min(left + 16) {
                        let i = y * width + x;
                        if (alpha[i] >= 0.5) != target_inside {
                            continue;
                        }
                        let j = x * height + y;
                        let border = if target_inside && canvas_border {
                            border_distance(x, y, width, height)
                        } else {
                            f32::INFINITY
                        };
                        if transposed_distance[j] > cutoff_squared && border > extent + 0.5 {
                            continue;
                        }
                        let mut d = refine(
                            transposed_distance[j].sqrt(),
                            transposed_offset[j],
                            alpha[i],
                        );
                        if target_inside && canvas_border {
                            d = d.min(refine(border + 0.5, 0.5, alpha[i]).min(border));
                        }
                        let s = if target_inside { -d } else { d };
                        coverage[i] = band_coverage(s, limits);
                    }
                }
            }
        }
    }
    coverage
}

fn border_distance(x: usize, y: usize, width: usize, height: usize) -> f32 {
    x.min(y).min(width - 1 - x).min(height - 1 - y) as f32 + 0.5
}

fn transpose(input: &[f32], output: &mut [f32], width: usize, height: usize) {
    const TILE: usize = 16;
    for top in (0..height).step_by(TILE) {
        for left in (0..width).step_by(TILE) {
            for y in top..height.min(top + TILE) {
                for x in left..width.min(left + TILE) {
                    output[x * height + y] = input[y * width + x];
                }
            }
        }
    }
}

fn refine(distance: f32, seed_offset: f32, alpha: f32) -> f32 {
    if alpha > 0.0 && alpha < 1.0 && distance <= std::f32::consts::SQRT_2 {
        (alpha - 0.5).abs()
    } else {
        (distance - seed_offset).max(0.0)
    }
}

fn band_coverage(s: f32, (lo, hi): (f32, f32)) -> f32 {
    ((s + 0.5).min(hi) - (s - 0.5).max(lo)).clamp(0.0, 1.0)
}

/// In the first separable pass all finite parabola heights are zero. Their
/// intersections are just midpoints, so two nearest-seed scans specialize the
/// FH envelope without divisions or an explicit stack. The column pass still
/// needs the general lower envelope because its input heights differ.
fn binary_row(alpha: &[f32], target_inside: bool, distance: &mut [f32], offset: &mut [f32]) {
    let mut delta = f32::INFINITY;
    let mut seed_offset = 0.0;
    for (x, &a) in alpha.iter().enumerate() {
        if (a >= 0.5) != target_inside {
            delta = 0.0;
            seed_offset = (a - 0.5).abs();
        }
        distance[x] = delta * delta;
        offset[x] = seed_offset;
        delta += 1.0;
    }
    delta = f32::INFINITY;
    seed_offset = 0.0;
    for (x, &a) in alpha.iter().enumerate().rev() {
        if (a >= 0.5) != target_inside {
            delta = 0.0;
            seed_offset = (a - 0.5).abs();
        }
        let squared = delta * delta;
        if squared < distance[x] {
            distance[x] = squared;
            offset[x] = seed_offset;
        }
        delta += 1.0;
    }
}

/// Reused lower-envelope workspace: each parabola is inserted and removed at
/// most once, making each row/column linear rather than dependent on band width.
struct Transform {
    input: Vec<f32>,
    offset: Vec<f32>,
    sites: Vec<usize>,
    starts: Vec<f32>,
}

impl Transform {
    fn new(size: usize) -> Self {
        Self {
            input: vec![0.0; size],
            offset: vec![0.0; size],
            sites: vec![0; size],
            starts: vec![0.0; size],
        }
    }

    fn run(&mut self, distance: &mut [f32], offset: &mut [f32]) {
        let mut count = 0;
        for q in 0..distance.len() {
            if !self.input[q].is_finite() {
                continue;
            }
            // An interior zero in a run can only win at its own location. Keep
            // the run's endpoints in the envelope and emit interior zeros below.
            if q > 0
                && q + 1 < distance.len()
                && self.input[q - 1] == 0.0
                && self.input[q] == 0.0
                && self.input[q + 1] == 0.0
            {
                continue;
            }
            let mut start = f32::NEG_INFINITY;
            while count > 0 {
                let p = self.sites[count - 1];
                // Factoring q*q-p*p avoids cancellation of large squared coordinates.
                start =
                    (self.input[q] - self.input[p]) / (2.0 * (q - p) as f32) + (q + p) as f32 * 0.5;
                if start > self.starts[count - 1] {
                    break;
                }
                count -= 1;
            }
            self.sites[count] = q;
            self.starts[count] = if count == 0 { f32::NEG_INFINITY } else { start };
            count += 1;
        }
        if count == 0 {
            distance.fill(f32::INFINITY);
            offset.fill(0.0);
            return;
        }
        let mut k = 0;
        for q in 0..distance.len() {
            if self.input[q] == 0.0 {
                distance[q] = 0.0;
                offset[q] = self.offset[q];
                continue;
            }
            while k + 1 < count && self.starts[k + 1] < q as f32 {
                k += 1;
            }
            let p = self.sites[k];
            let delta = q as f32 - p as f32;
            distance[q] = delta * delta + self.input[p];
            offset[q] = self.offset[p];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 0.05, "{actual} != {expected}");
    }

    #[test]
    fn outline_horizontal_positions() {
        let alpha: Vec<_> = (0..12 * 5)
            .map(|i| if i / 5 < 6 { 1.0 } else { 0.0 })
            .collect();
        for (position, rows) in [
            (
                Position::Inside,
                [0., 0., 0., 1., 1., 1., 0., 0., 0., 0., 0., 0.],
            ),
            (
                Position::Outside,
                [0., 0., 0., 0., 0., 0., 1., 1., 1., 0., 0., 0.],
            ),
            (
                Position::Center,
                [0., 0., 0., 0., 0.5, 1., 1., 0.5, 0., 0., 0., 0.],
            ),
        ] {
            let coverage = outline_coverage(&alpha, 5, 12, 3.0, position, false);
            for (i, &value) in coverage.iter().enumerate() {
                close(value, rows[i / 5]);
            }
        }
    }

    #[test]
    fn outline_disc_ring() {
        let alpha: Vec<_> = (0..65 * 65)
            .map(|i| {
                let x = (i % 65) as f32 - 32.0;
                let y = (i / 65) as f32 - 32.0;
                if x.hypot(y) <= 20.0 { 1.0 } else { 0.0 }
            })
            .collect();
        let coverage = outline_coverage(&alpha, 65, 65, 4.0, Position::Outside, false);
        for angle in 0..16 {
            let theta = angle as f32 * std::f32::consts::TAU / 16.0;
            for (radius, expected) in [(19.0, 0.0), (22.0, 1.0), (25.0, 0.0)] {
                let x = (32.0 + radius * theta.cos()).round() as usize;
                let y = (32.0 + radius * theta.sin()).round() as usize;
                close(coverage[y * 65 + x], expected);
            }
        }
    }

    #[test]
    fn outline_canvas_border() {
        for position in [Position::Inside, Position::Center, Position::Outside] {
            assert!(
                outline_coverage(&[1.0; 81], 9, 9, 3.0, position, false)
                    .iter()
                    .all(|&v| v == 0.0)
            );
            let coverage = outline_coverage(&[1.0; 81], 9, 9, 3.0, position, true);
            for y in 0..9 {
                for x in 0..9 {
                    let depth = x.min(y).min(8 - x).min(8 - y);
                    let expected = match position {
                        Position::Inside => {
                            if depth < 3 {
                                1.0
                            } else {
                                0.0
                            }
                        }
                        Position::Center => match depth {
                            0 => 1.0,
                            1 => 0.5,
                            _ => 0.0,
                        },
                        Position::Outside => 0.0,
                    };
                    close(coverage[y * 9 + x], expected);
                }
            }
        }
    }

    #[test]
    fn outline_empty_and_invalid_band() {
        assert!(outline_coverage(&[], 0, 10, 3.0, Position::Inside, true).is_empty());
        for band in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(
                outline_coverage(&[1.0; 9], 3, 3, band, Position::Inside, true),
                vec![0.0; 9]
            );
        }
        assert_eq!(
            outline_coverage(&[0.0; 9], 3, 3, 3.0, Position::Outside, true),
            vec![0.0; 9]
        );
    }

    #[test]
    fn outline_single_dot() {
        let mut alpha = [0.0; 81];
        alpha[40] = 1.0;
        let coverage = outline_coverage(&alpha, 9, 9, 2.0, Position::Outside, false);
        for y in 0..9 {
            for x in 0..9 {
                let r = (x as f32 - 4.0).hypot(y as f32 - 4.0);
                let expected = if r == 0.0 {
                    0.0
                } else {
                    (3.0 - r).clamp(0.0, 1.0)
                };
                close(coverage[y * 9 + x], expected);
                close(coverage[y * 9 + x], coverage[x * 9 + y]);
                close(coverage[y * 9 + x], coverage[(8 - y) * 9 + 8 - x]);
            }
        }
    }

    #[test]
    fn outline_fractional_alpha_and_width() {
        let alpha = [1.0, 1.0, 0.75, 0.0, 0.0, 0.0];
        let coverage = outline_coverage(&alpha, 1, 6, 1.5, Position::Outside, false);
        for (actual, expected) in coverage.into_iter().zip([0.0, 0.0, 0.25, 1.0, 0.25, 0.0]) {
            close(actual, expected);
        }
        close(
            outline_coverage(&[1.0, 0.5, 0.0], 1, 3, 1.0, Position::Outside, false)[1],
            0.5,
        );
        close(
            outline_coverage(&[1.0, 0.25, 0.0], 1, 3, 1.0, Position::Inside, false)[1],
            0.25,
        );
    }

    #[test]
    #[should_panic(expected = "outline alpha length must equal width * height")]
    fn outline_length_mismatch() {
        outline_coverage(&[0.0], 2, 2, 1.0, Position::Inside, false);
    }

    #[test]
    fn outline_edt_matches_brute_force() {
        let mut transform = Transform::new(31);
        for phase in 0..31 {
            for x in 0..31 {
                transform.input[x] = if (x * 17 + phase * 7) % 11 < 3 {
                    ((x * 13) % 29) as f32
                } else {
                    f32::INFINITY
                };
                transform.offset[x] = x as f32;
            }
            let mut distance = [0.0; 31];
            let mut offset = [0.0; 31];
            transform.run(&mut distance, &mut offset);
            for q in 0..31 {
                let expected = (0..31)
                    .map(|p| (q as f32 - p as f32).powi(2) + transform.input[p])
                    .fold(f32::INFINITY, f32::min);
                assert_eq!(distance[q], expected);
                let p = offset[q] as usize;
                assert_eq!(
                    distance[q],
                    (q as f32 - p as f32).powi(2) + transform.input[p]
                );
            }
        }
    }

    #[test]
    fn outline_small_masks_match_brute_force() {
        let (width, height) = (9, 7);
        for phase in 0..4 {
            let alpha: Vec<_> = (0..width * height)
                .map(|i| {
                    if (i * 17 + phase * 3) % 23 < 5 {
                        1.0
                    } else {
                        0.0
                    }
                })
                .collect();
            for border in [false, true] {
                for (position, lo, hi) in [
                    (Position::Inside, -1.25, 0.0),
                    (Position::Center, -0.625, 0.625),
                    (Position::Outside, 0.0, 1.25),
                ] {
                    let coverage = outline_coverage(&alpha, width, height, 1.25, position, border);
                    for (i, &a) in alpha.iter().enumerate() {
                        let x = i % width;
                        let y = i / width;
                        let mut d = f32::INFINITY;
                        for (j, &b) in alpha.iter().enumerate() {
                            if a != b {
                                let dx = x as f32 - (j % width) as f32;
                                let dy = y as f32 - (j / width) as f32;
                                d = d.min(dx.hypot(dy) - 0.5);
                            }
                        }
                        if a == 1.0 && border {
                            d = d.min(border_distance(x, y, width, height));
                        }
                        let s = if a == 1.0 { -d } else { d };
                        close(
                            coverage[i],
                            ((s + 0.5).min(hi) - (s - 0.5).max(lo)).clamp(0.0, 1.0),
                        );
                    }
                }
            }
        }
        assert_eq!(
            outline_coverage(&[1.0, 0.0, 0.0], 3, 1, 500.0, Position::Outside, false),
            vec![0.0, 1.0, 1.0]
        );
    }

    #[test]
    #[ignore = "manual single-thread release performance measurement"]
    fn outline_performance_4096() {
        let alpha: Vec<_> = (0..4096 * 4096)
            .map(|i| {
                let x = (i % 4096) as f32 - 2048.0;
                let y = (i / 4096) as f32 - 2048.0;
                (1400.5 - x.hypot(y)).clamp(0.0, 1.0)
            })
            .collect();
        let start = std::time::Instant::now();
        let coverage = outline_coverage(&alpha, 4096, 4096, 4.0, Position::Center, true);
        eprintln!("4096x4096 single-thread outline: {:?}", start.elapsed());
        assert!(coverage.iter().any(|&v| v > 0.0));
    }
}
