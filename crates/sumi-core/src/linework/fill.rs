//! Nonzero-winding shape fills, following GrazySAI's MIT-licensed vector renderer.
//! Cubics use 16 chords. Area integration of those chords is analytic (rather
//! than the reference's 16 vertical samples per pixel).

pub type Pt = [f64; 2];
/// One closed outline: the cubic segments [p0, c0, c1, p1] of a path, already in canvas
/// pixels (the caller builds them, closing the path).
pub type Outline = Vec<[Pt; 4]>;

/// Coverage of a pixel rectangle.
#[derive(Clone, Debug, PartialEq)]
pub struct Coverage {
    /// Top-left pixel of the rectangle.
    pub x0: i32,
    pub y0: i32,
    pub width: usize,
    pub height: usize,
    /// Row-major opacity 0..=1 per pixel, already through `shape_opacity`.
    pub alpha: Vec<f32>,
}

/// SAI's coverage → opacity curve.
pub fn shape_opacity(c: f32) -> f32 {
    c * (1.0 - 0.16 * (1.0 - c.powi(10)))
}

fn cubic_at(s: &[Pt; 4], t: f64) -> Pt {
    let u = 1.0 - t;
    std::array::from_fn(|i| {
        u * u * u * s[0][i]
            + 3.0 * u * u * t * s[1][i]
            + 3.0 * u * t * t * s[2][i]
            + t * t * t * s[3][i]
    })
}

#[derive(Clone, Copy)]
struct Edge {
    a: Pt,
    b: Pt,
    wind: i64,
}

impl Edge {
    fn x(self, y: f64) -> f64 {
        let t = (y - self.a[1]) / (self.b[1] - self.a[1]);
        (1.0 - t) * self.a[0] + t * self.b[0]
    }
}

/// Fill the outlines of one SAI shape using nonzero winding (opposite winding
/// can create holes). Returns the tight bounding rectangle of covered pixels,
/// intersected with the optional half-open canvas `clip = [x0, y0, x1, y1)`.
///
/// Like GrazySAI's `fill_shape`, even one or two cubics are filled if their
/// flattened, closed polygon encloses area; straight lines produce no fill.
/// No thin-stroke fallback is synthesized. Nonfinite outlines are ignored.
/// Allocations exceeding the reference's 2^29-pixel limit return `None`;
/// provide a canvas clip when working with very large outlines.
pub fn fill(outlines: &[Outline], clip: Option<[i32; 4]>) -> Option<Coverage> {
    let mut result = coverage(outlines, clip)?;
    for c in &mut result.alpha {
        *c = shape_opacity(*c);
    }
    Some(result)
}

// Kept separate so area tests measure geometric coverage, not curved opacity.
fn coverage(outlines: &[Outline], clip: Option<[i32; 4]>) -> Option<Coverage> {
    let mut edges = Vec::new();
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for outline in outlines {
        if outline.is_empty() || !outline.iter().flatten().flatten().all(|v| v.is_finite()) {
            continue;
        }
        let mut points = vec![outline[0][0]];
        for segment in outline {
            points.extend((1..=16).map(|k| cubic_at(segment, f64::from(k) / 16.0)));
        }
        if !points.iter().flatten().all(|v| v.is_finite()) {
            continue;
        }
        points.push(points[0]);
        for pair in points.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            for i in 0..2 {
                lo[i] = lo[i].min(a[i]);
                hi[i] = hi[i].max(a[i]);
            }
            if a[1] < b[1] {
                edges.push(Edge { a, b, wind: 1 });
            } else if b[1] < a[1] {
                edges.push(Edge {
                    a: b,
                    b: a,
                    wind: -1,
                });
            }
        }
    }
    let clip = clip.unwrap_or([i32::MIN, i32::MIN, i32::MAX, i32::MAX]);
    let left = lo[0].floor().max(f64::from(clip[0]));
    let top = lo[1].floor().max(f64::from(clip[1]));
    let right = hi[0].ceil().min(f64::from(clip[2]));
    let bottom = hi[1].ceil().min(f64::from(clip[3]));
    if edges.is_empty() || right <= left || bottom <= top {
        return None;
    }
    let (width, height) = ((right - left) as usize, (bottom - top) as usize);
    let len = width.checked_mul(height)?;
    if len > 1 << 29 {
        return None;
    }
    let mut alpha = Vec::new();
    alpha.try_reserve_exact(len).ok()?;
    alpha.resize(len, 0.0);
    edges.retain(|e| e.a[1] < bottom && e.b[1] > top);

    // Between vertices and edge intersections, crossing order is constant.
    // Splitting there makes the nonzero spans trapezoids, even for self-crossings.
    let mut events = vec![top, bottom];
    for (i, e) in edges.iter().enumerate() {
        events.push(e.a[1].clamp(top, bottom));
        events.push(e.b[1].clamp(top, bottom));
        for f in &edges[..i] {
            let a = e.a[1].max(f.a[1]).max(top);
            let b = e.b[1].min(f.b[1]).min(bottom);
            if a >= b {
                continue;
            }
            let da = e.x(a) - f.x(a);
            let db = e.x(b) - f.x(b);
            if (da < 0.0 && db > 0.0) || (da > 0.0 && db < 0.0) {
                events.push(a + (b - a) * (da / (da - db)));
            }
        }
    }
    events.sort_by(f64::total_cmp);
    events.dedup();
    let mut crossings: Vec<&Edge> = Vec::new();
    let mut row_area = vec![0.0; width];
    let mut event = 0;
    for row in 0..height {
        row_area.fill(0.0);
        let mut y = top + row as f64;
        let end = y + 1.0;
        while y < end {
            while event < events.len() && events[event] <= y {
                event += 1;
            }
            let next = events.get(event).copied().unwrap_or(end).min(end);
            let mid = y + (next - y) * 0.5;
            crossings.clear();
            crossings.extend(edges.iter().filter(|e| e.a[1] <= mid && mid < e.b[1]));
            crossings.sort_by(|a, b| a.x(mid).total_cmp(&b.x(mid)));
            let mut wind = 0;
            let mut start = None;
            for &edge in &crossings {
                let previous = wind;
                wind += edge.wind;
                if previous == 0 && wind != 0 {
                    start = Some(edge);
                } else if wind == 0
                    && let Some(a) = start.take()
                {
                    add_span(
                        &mut row_area,
                        [a.x(y) - left, a.x(next) - left],
                        [edge.x(y) - left, edge.x(next) - left],
                        next - y,
                    );
                }
            }
            y = next;
        }
        for (dst, area) in alpha[row * width..(row + 1) * width]
            .iter_mut()
            .zip(&row_area)
        {
            *dst = area.clamp(0.0, 1.0) as f32;
        }
    }
    // Canceled outlines and empty margins must not expand the returned bounds.
    let (mut x0, mut y0, mut x1, mut y1) = (width, height, 0, 0);
    for (i, &a) in alpha.iter().enumerate() {
        if a > 0.0 {
            x0 = x0.min(i % width);
            x1 = x1.max(i % width + 1);
            y0 = y0.min(i / width);
            y1 = y1.max(i / width + 1);
        }
    }
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let cropped_width = x1 - x0;
    for row in y0..y1 {
        alpha.copy_within(
            row * width + x0..row * width + x1,
            (row - y0) * cropped_width,
        );
    }
    alpha.truncate(cropped_width * (y1 - y0));
    Some(Coverage {
        x0: (left + x0 as f64) as i32,
        y0: (top + y0 as f64) as i32,
        width: cropped_width,
        height: y1 - y0,
        alpha,
    })
}

// Integral over t=0..1 of clamp(lerp(a,b,t), 0, 1). Split at pixel sides;
// each remaining piece is linear, so the trapezoidal rule is exact.
fn clamped_area(a: f64, b: f64) -> f64 {
    let mut cuts = [0.0, 1.0, 0.0, 1.0];
    if a != b {
        cuts[2] = (-a / (b - a)).clamp(0.0, 1.0);
        cuts[3] = ((1.0 - a) / (b - a)).clamp(0.0, 1.0);
    }
    cuts.sort_by(f64::total_cmp);
    cuts.windows(2)
        .map(|t| {
            let at = |t: f64| ((1.0 - t) * a + t * b).clamp(0.0, 1.0);
            (t[1] - t[0]) * (at(t[0]) + at(t[1])) * 0.5
        })
        .sum()
}

fn add_span(row: &mut [f64], left: [f64; 2], right: [f64; 2], height: f64) {
    let first = left[0].min(left[1]).floor().clamp(0.0, row.len() as f64) as usize;
    let last = right[0].max(right[1]).ceil().clamp(0.0, row.len() as f64) as usize;
    for (x, value) in row.iter_mut().enumerate().take(last).skip(first) {
        let x = x as f64;
        *value += height
            * (clamped_area(right[0] - x, right[1] - x) - clamped_area(left[0] - x, left[1] - x))
                .max(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn polygon(points: &[Pt]) -> Outline {
        (0..points.len())
            .map(|i| {
                let a = points[i];
                let b = points[(i + 1) % points.len()];
                [a, a, b, b]
            })
            .collect()
    }

    fn square(x: f64, y: f64, size: f64) -> Outline {
        polygon(&[[x, y], [x + size, y], [x + size, y + size], [x, y + size]])
    }

    fn reverse(outline: &Outline) -> Outline {
        outline
            .iter()
            .rev()
            .map(|s| [s[3], s[2], s[1], s[0]])
            .collect()
    }

    fn pixel(c: &Coverage, x: i32, y: i32) -> f32 {
        let (x, y) = (
            i64::from(x) - i64::from(c.x0),
            i64::from(y) - i64::from(c.y0),
        );
        if x < 0 || y < 0 || x as usize >= c.width || y as usize >= c.height {
            0.0
        } else {
            c.alpha[y as usize * c.width + x as usize]
        }
    }

    #[test]
    fn integer_square_has_exactly_one_hundred_full_pixels() {
        let c = fill(&[square(-3.0, 2.0, 10.0)], None).unwrap();
        assert_eq!((c.x0, c.y0, c.width, c.height), (-3, 2, 10, 10));
        assert_eq!(c.alpha, vec![1.0; 100]);
    }

    #[test]
    fn half_pixel_edges_and_corners() {
        let c = fill(&[square(0.5, 0.5, 10.0)], None).unwrap();
        assert_eq!((c.width, c.height), (11, 11));
        for (x, y) in [(0, 5), (10, 5), (5, 0), (5, 10)] {
            assert!((pixel(&c, x, y) - shape_opacity(0.5)).abs() < 1e-6);
        }
        assert!((pixel(&c, 0, 0) - shape_opacity(0.25)).abs() < 1e-6);
        assert_eq!(pixel(&c, 5, 5), 1.0);
    }

    #[test]
    fn circle_area() {
        let r = 20.0;
        let h = 0.5523 * r;
        let circle = vec![
            [[r, 0.0], [r, h], [h, r], [0.0, r]],
            [[0.0, r], [-h, r], [-r, h], [-r, 0.0]],
            [[-r, 0.0], [-r, -h], [-h, -r], [0.0, -r]],
            [[0.0, -r], [h, -r], [r, -h], [r, 0.0]],
        ];
        let c = coverage(&[circle], None).unwrap();
        let area: f64 = c.alpha.iter().map(|&v| f64::from(v)).sum();
        let expected = std::f64::consts::PI * r * r;
        assert!((area - expected).abs() / expected < 0.01);
    }

    #[test]
    fn nonzero_winding_holes_overlap_and_cancellation() {
        let outer = square(0.0, 0.0, 10.0);
        let inner = square(3.0, 3.0, 4.0);
        let hole = fill(&[outer.clone(), reverse(&inner)], None).unwrap();
        for y in 0..10 {
            for x in 0..10 {
                let expected = if (3..7).contains(&x) && (3..7).contains(&y) {
                    0.0
                } else {
                    1.0
                };
                assert_eq!(pixel(&hole, x, y), expected);
            }
        }
        let solid = fill(&[outer.clone(), inner], None).unwrap();
        assert_eq!(solid.alpha, vec![1.0; 100]);
        assert!(fill(&[outer.clone(), reverse(&outer)], None).is_none());
        let overlap = fill(&[outer.clone(), outer], None).unwrap();
        assert_eq!(overlap.alpha, vec![1.0; 100]);
    }

    #[test]
    fn clipping_and_tight_bounds() {
        let s = square(-2.5, -2.5, 10.0);
        let full = fill(std::slice::from_ref(&s), None).unwrap();
        let clipped = fill(&[s], Some([-1, 1, 9, 5])).unwrap();
        assert_eq!(
            (clipped.x0, clipped.y0, clipped.width, clipped.height),
            (-1, 1, 9, 4)
        );
        for y in 1..5 {
            for x in -1..8 {
                assert_eq!(pixel(&full, x, y), pixel(&clipped, x, y));
            }
        }
        let canceled = square(-100.0, -100.0, 10.0);
        let tight = fill(
            &[canceled.clone(), reverse(&canceled), square(2.0, 3.0, 1.0)],
            None,
        )
        .unwrap();
        assert_eq!(
            (tight.x0, tight.y0, tight.width, tight.height),
            (2, 3, 1, 1)
        );
        for clip in [[0, 0, 0, 1], [2, 2, 1, 1], [20, 20, 30, 30]] {
            assert!(fill(&[square(0.0, 0.0, 10.0)], Some(clip)).is_none());
        }
    }

    #[test]
    fn empty_degenerate_and_nonfinite() {
        assert!(fill(&[], None).is_none());
        for outline in [
            vec![],
            vec![[[2.0, 3.0]; 4]],
            polygon(&[[0.0, 0.0], [10.0, 10.0]]),
            square(0.0, 0.0, 0.0),
            vec![[[f64::NAN, 1.0]; 4]],
            vec![[[f64::INFINITY, 1.0]; 4]],
        ] {
            assert!(fill(&[outline], None).is_none());
        }
    }

    #[test]
    fn short_curved_paths_are_filled_like_grazysai() {
        let one = vec![[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 0.0]]];
        assert!(fill(&[one], None).is_some());
        let two = vec![
            [[0.0, 0.0], [0.0, -3.0], [4.0, -3.0], [4.0, 0.0]],
            [[4.0, 0.0], [4.0, 3.0], [0.0, 3.0], [0.0, 0.0]],
        ];
        assert!(fill(&[two], None).is_some());
    }

    #[test]
    fn huge_coordinates_clip_before_allocation_and_rasterization() {
        let huge = square(-1e7, -1e7, 2e7);
        let c = fill(&[huge], Some([0, 0, 8, 8])).unwrap();
        assert_eq!(c.alpha, vec![1.0; 64]);
        assert!(fill(&[square(1e7, 1e7, 10.0)], Some([0, 0, 8, 8])).is_none());
        let far = fill(&[square(1e7, 1e7, 2.0)], None).unwrap();
        assert_eq!(
            (far.x0, far.y0, far.width, far.height),
            (10_000_000, 10_000_000, 2, 2)
        );
    }

    #[test]
    fn exact_triangle_and_subsample_height() {
        let c = coverage(&[polygon(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]])], None).unwrap();
        assert_eq!(c.alpha, vec![0.5]);
        let thin = polygon(&[[0.0, 0.001], [1.0, 0.001], [1.0, 0.002], [0.0, 0.002]]);
        let c = coverage(&[thin], None).unwrap();
        assert!((c.alpha[0] - 0.001).abs() < 1e-8);
    }

    #[test]
    fn crossing_edges_split_inside_a_pixel() {
        let bow = polygon(&[[0.0, 0.0], [1.0, 1.0], [0.0, 1.0], [1.0, 0.0]]);
        let c = coverage(&[bow], None).unwrap();
        assert!((c.alpha[0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn opacity_curve_endpoints_and_midpoint() {
        assert_eq!(shape_opacity(0.0), 0.0);
        assert_eq!(shape_opacity(1.0), 1.0);
        assert!((shape_opacity(0.5) - 0.42007813).abs() < 1e-7);
    }
}
