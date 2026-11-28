//! Polygon coverage: the exact fraction of each pixel's area inside a set of
//! polygons (non-zero winding), used by the rectangle and lasso selections.
//!
//! Ported from GrazySAI (`crates/paint-core/src/vector.rs`: `Pt`, `coverage`,
//! `add_span`; commit 0dece6ff075471c662c1aaf62d67ff750df37fc9).
//! MIT License, Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md.

/// A point in canvas coordinates (x, y).
pub type Pt = [f64; 2];

/// Coverage of pixels by polygons (non-zero winding rule): the fraction of
/// each pixel's area, 0..=1. Vertically `SUB` sub-rows per pixel, horizontally
/// exact fractions.
///
/// Returns the top-left corner, width, height and the row-major coverage.
/// Degenerate input (no points, non-finite coordinates, or an area over 2^29
/// pixels) yields an empty result.
pub fn coverage(polys: &[Vec<Pt>]) -> (i32, i32, usize, usize, Vec<f32>) {
    const SUB: usize = 16;
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in polys.iter().flatten() {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    if x0 > x1 || !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return (0, 0, 0, 0, Vec::new());
    }
    // Only computed where a canvas can be (sides up to 100 000 px, with a
    // margin): a corrupt shape of millions of pixels would otherwise need
    // hundreds of gigabytes.
    let (left, top) = (
        x0.clamp(LO, HI).floor() as i32,
        y0.clamp(LO, HI).floor() as i32,
    );
    let (right, bottom) = (
        x1.clamp(LO, HI).ceil() as i32,
        y1.clamp(LO, HI).ceil() as i32,
    );
    let (w, h) = (
        (right - left).max(1) as usize,
        (bottom - top).max(1) as usize,
    );
    if w * h > 1 << 29 {
        return (0, 0, 0, 0, Vec::new());
    }
    let mut cov = vec![0f32; w * h];
    let mut cross: Vec<(f64, i32)> = Vec::new();
    for row in 0..h {
        for sub in 0..SUB {
            let y = top as f64 + row as f64 + (sub as f64 + 0.5) / SUB as f64;
            cross.clear();
            for poly in polys {
                for i in 0..poly.len() {
                    let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                    if (a[1] <= y) != (b[1] <= y) {
                        let t = (y - a[1]) / (b[1] - a[1]);
                        cross.push((a[0] + t * (b[0] - a[0]), if b[1] > a[1] { 1 } else { -1 }));
                    }
                }
            }
            cross.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut wind = 0;
            for i in 0..cross.len() {
                let was = wind;
                wind += cross[i].1;
                if was == 0 && wind != 0 {
                    // Start of a filled span; it ends where the winding is zero again.
                    let start = cross[i].0;
                    let mut j = i + 1;
                    let mut wj = wind;
                    while j < cross.len() {
                        wj += cross[j].1;
                        if wj == 0 {
                            break;
                        }
                        j += 1;
                    }
                    let end = cross.get(j).map_or(start, |c| c.0);
                    add_span(
                        &mut cov[row * w..(row + 1) * w],
                        start - left as f64,
                        end - left as f64,
                        1.0 / SUB as f32,
                    );
                }
            }
        }
    }
    (left, top, w, h, cov)
}

/// The part of the plane [`coverage`] computes, per axis (the same limits as
/// GrazySAI).
pub(crate) const LO: f64 = -4096.0;
pub(crate) const HI: f64 = 104_096.0;

fn add_span(row: &mut [f32], a: f64, b: f64, k: f32) {
    let (a, b) = (a.max(0.0), b.min(row.len() as f64));
    if b <= a {
        return;
    }
    let (ia, ib) = (a.floor() as usize, b.floor() as usize);
    if ia == ib {
        row[ia] += (b - a) as f32 * k;
        return;
    }
    row[ia] += (ia as f64 + 1.0 - a) as f32 * k;
    let n = row.len();
    for v in &mut row[ia + 1..ib.min(n)] {
        *v += k;
    }
    if ib < row.len() {
        row[ib] += (b - ib as f64) as f32 * k;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(c: &(i32, i32, usize, usize, Vec<f32>), x: i32, y: i32) -> f32 {
        let (l, t, w, h, v) = c;
        let (i, j) = (x - l, y - t);
        if i < 0 || j < 0 || i as usize >= *w || j as usize >= *h {
            return 0.0;
        }
        v[j as usize * w + i as usize]
    }

    #[test]
    fn square_is_fully_covered_and_half_pixel_is_half() {
        let c = coverage(&[vec![[1.0, 1.0], [4.5, 1.0], [4.5, 3.0], [1.0, 3.0]]]);
        assert_eq!((c.0, c.1, c.2, c.3), (1, 1, 4, 2));
        assert_eq!(at(&c, 1, 1), 1.0);
        assert_eq!(at(&c, 3, 2), 1.0);
        assert_eq!(at(&c, 4, 1), 0.5);
        assert_eq!(at(&c, 0, 1), 0.0);
    }

    #[test]
    fn triangle_area_sums_and_winding_unions_overlaps() {
        // right triangle with legs 10: area 50
        let c = coverage(&[vec![[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]]]);
        let sum: f32 = c.4.iter().sum();
        assert!((sum - 50.0).abs() < 0.2, "{sum}");
        // two overlapping squares with the same orientation: non-zero winding
        // covers the overlap once
        let a = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]];
        let b = vec![[2.0, 0.0], [6.0, 0.0], [6.0, 4.0], [2.0, 4.0]];
        let c = coverage(&[a, b]);
        assert_eq!(at(&c, 3, 2), 1.0);
        let sum: f32 = c.4.iter().sum();
        assert!((sum - 24.0).abs() < 1e-3);
    }

    #[test]
    fn degenerate_input_is_empty() {
        assert!(coverage(&[]).4.is_empty());
        assert!(
            coverage(&[vec![[f64::INFINITY, 0.0], [1.0, 1.0], [0.0, 1.0]]])
                .4
                .is_empty()
        );
    }
}
