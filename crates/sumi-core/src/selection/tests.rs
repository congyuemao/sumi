//! Tests for `selection`. Those named after GrazySAI tests are ported from
//! `crates/paint-core/src/selection.rs` and `crates/paint-core/tests/core.rs`
//! (commit 0dece6ff075471c662c1aaf62d67ff750df37fc9; MIT License,
//! Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md).

use super::*;

/// GrazySAI's `from_rgba8`: straight 8-bit → its `u16` premultiplied pixel,
/// here as `f32` (exactly the same values / 2^15).
fn from_rgba8(c: [u8; 4]) -> Px {
    let one = 32768u32;
    let a = (c[3] as u32 * one + 127) / 255;
    let f = |v: u8| -> f32 {
        let v = (v as u32 * one + 127) / 255;
        ((v * a + one / 2) / one) as f32 / one as f32
    };
    [f(c[0]), f(c[1]), f(c[2]), a as f32 / one as f32]
}

fn put(t: &mut Tiles, x: i32, y: i32, p: Px) {
    t.entry(tile_key(x, y))
        .or_insert_with(Tile::transparent)
        .set(
            x.rem_euclid(TILE_I32) as usize,
            y.rem_euclid(TILE_I32) as usize,
            p,
        );
}

fn count(m: &Mask, pred: impl Fn(f32) -> bool) -> usize {
    m.tiles
        .values()
        .map(|t| t.iter().filter(|&&v| pred(v)).count())
        .sum()
}

#[test]
fn ellipse_coverage_is_smooth_symmetric_and_inscribed() {
    let bounds = [0, 0, 20, 20];
    let aa = ellipse([2.0, 4.0, 18.0, 16.0], true, bounds);
    assert_eq!(aa.get(10, 10), 1.0);
    assert_eq!(aa.get(1, 10), 0.0);
    assert_eq!(aa.get(2, 4), 0.0);
    assert!(aa.get(9, 4) > 0.0 && aa.get(9, 4) < 1.0);
    let area: f32 = aa.tiles.values().flat_map(|t| t.iter()).sum();
    assert!((area - std::f32::consts::PI * 8.0 * 6.0).abs() < 0.05);
    for y in 0..20 {
        for x in 0..20 {
            assert_eq!(aa.get(x, y), aa.get(19 - x, 19 - y));
        }
    }
    let hard = ellipse([2.0, 4.0, 18.0, 16.0], false, bounds);
    assert!(
        hard.tiles
            .values()
            .flat_map(|t| t.iter())
            .all(|&v| v == 0.0 || v == 1.0)
    );
    assert_eq!(hard.get(10, 10), 1.0);
    assert_eq!(hard.get(2, 4), 0.0);
}

#[test]
fn ellipse_accepts_reversed_tiny_and_degenerate_rectangles() {
    let clip = [0, 0, 20, 20];
    let expected = ellipse([2.0, 4.0, 18.0, 16.0], true, clip);
    for rect in [
        [18.0, 4.0, 2.0, 16.0],
        [2.0, 16.0, 18.0, 4.0],
        [18.0, 16.0, 2.0, 4.0],
    ] {
        assert_eq!(ellipse(rect, true, clip), expected);
    }
    let tiny = ellipse([0.11, 0.11, 0.21, 0.21], true, clip);
    assert!((tiny.get(0, 0) - std::f32::consts::PI * 0.05 * 0.05).abs() < 0.0001);
    assert_eq!(tiny.bounds(), Some((0, 0, 1, 1)));
    for rect in [
        [1.0, 1.0, 1.0, 2.0],
        [1.0, 1.0, 2.0, 1.0],
        [0.0; 4],
        [f64::NAN; 4],
    ] {
        assert!(ellipse(rect, true, clip).tiles.is_empty());
    }
}

#[test]
fn ellipse_clipping_preserves_the_original_curve() {
    let rect = [-10.0, -8.0, 20.0, 16.0];
    let full = ellipse(rect, true, [-20, -20, 30, 30]);
    let clipped = ellipse(rect, true, [0, 0, 10, 10]);
    for y in 0..10 {
        for x in 0..10 {
            assert_eq!(clipped.get(x, y), full.get(x, y));
        }
    }
    assert_eq!(clipped.get(-1, 5), 0.0);
    assert_eq!(clipped.get(10, 5), 0.0);
    assert_eq!(
        ellipse([-1e300, -1e300, 1e300, 1e300], true, [0, 0, 10, 10]),
        super::rect(0.0, 0.0, 10.0, 10.0)
    );
}

#[test]
fn rectangle_and_modes() {
    let mut s = Mask::new();
    assert!(s.is_empty());
    assert_eq!(s.amount(5, 5), 1.0);
    assert_eq!(s.limit_tile((0, 0)), None);
    s.combine(&rect(0.0, 0.0, 10.0, 10.0), Combine::Replace);
    assert_eq!(s.amount(5, 5), 1.0);
    assert_eq!(s.amount(15, 5), 0.0);
    s.combine(&rect(5.0, 0.0, 20.0, 10.0), Combine::Add);
    assert_eq!(s.amount(15, 5), 1.0);
    s.combine(&rect(0.0, 0.0, 3.0, 10.0), Combine::Subtract);
    assert_eq!(s.amount(1, 5), 0.0);
    s.combine(&rect(10.0, 0.0, 30.0, 10.0), Combine::Intersect);
    assert_eq!((s.amount(8, 5), s.amount(12, 5)), (0.0, 1.0));
    assert_eq!(s.bounds(), Some((10, 0, 20, 10)));
    // a tile with no selection while a selection exists forbids editing
    assert!(s.limit_tile((5, 5)).unwrap().iter().all(|&v| v == 0.0));
}

#[test]
fn combine_modes_with_partial_values_and_modifiers() {
    assert_eq!(Combine::from_modifiers(false, false), Combine::Replace);
    assert_eq!(Combine::from_modifiers(true, false), Combine::Add);
    assert_eq!(Combine::from_modifiers(false, true), Combine::Subtract);
    assert_eq!(Combine::from_modifiers(true, true), Combine::Intersect);
    let half = rect(0.0, 0.0, 4.5, 1.0); // pixel 4 is half selected
    let mut s = rect(0.0, 0.0, 10.0, 1.0);
    s.combine(&half, Combine::Subtract);
    assert_eq!((s.get(3, 0), s.get(4, 0), s.get(5, 0)), (0.0, 0.5, 1.0));
    let mut s = rect(4.0, 0.0, 10.0, 1.0);
    s.combine(&half, Combine::Intersect);
    assert_eq!((s.get(3, 0), s.get(4, 0), s.get(5, 0)), (0.0, 0.5, 0.0));
    let mut s = rect(4.0, 0.0, 10.0, 1.0);
    s.combine(&half, Combine::Add);
    assert_eq!((s.get(3, 0), s.get(4, 0), s.get(5, 0)), (1.0, 1.0, 1.0));
    // subtracting everything leaves "no selection" (no tiles), as in GrazySAI
    let mut s = rect(0.0, 0.0, 10.0, 10.0);
    s.combine(&rect(-5.0, -5.0, 20.0, 20.0), Combine::Subtract);
    assert!(s.tiles.is_empty() && s.is_empty());
    // intersecting with a far-away area likewise
    let mut s = rect(0.0, 0.0, 10.0, 10.0);
    s.combine(&rect(600.0, 600.0, 610.0, 610.0), Combine::Intersect);
    assert!(s.tiles.is_empty());
}

#[test]
fn selection_from_layer_opacity() {
    let mut px = Tiles::new();
    put(&mut px, 3, 4, from_rgba8([10, 20, 30, 128]));
    let m = from_opacity(&px);
    assert_eq!(m.get(3, 4), pixel(&px, 3, 4)[3]);
    assert_eq!(m.get(4, 4), 0.0);
    assert!(from_opacity(&Tiles::new()).tiles.is_empty());
}

#[test]
fn grow_and_shrink_by_one_pixel() {
    let mut s = rect(5.0, 5.0, 10.0, 10.0);
    s.grow(true);
    assert_eq!(s.bounds(), Some((4, 4, 11, 11)));
    // the first step is a 3×3 square: corners are included
    assert_eq!(s.get(4, 4), 1.0);
    s.grow(false);
    s.grow(false);
    assert_eq!(s.bounds(), Some((6, 6, 9, 9)));
    // shrinking away everything leaves no selection
    s.grow_by(3, false);
    assert!(s.tiles.is_empty());
}

#[test]
fn grow_by_cuts_corners_like_sai() {
    // SAI 2017: a rectangle +25 px: the sides move by 25, corners cut by 12 px
    let mut s = rect(100.0, 100.0, 200.0, 180.0);
    s.grow_by(25, true);
    assert_eq!(s.bounds(), Some((75, 75, 225, 205)));
    let top: Vec<i32> = (0..300).filter(|&x| s.amount(x, 75) > 0.0).collect();
    assert_eq!((top[0], *top.last().unwrap()), (75 + 12, 224 - 12));
    s.grow_by(25, false);
    assert_eq!(s.bounds(), Some((100, 100, 200, 180)));
}

#[test]
fn grow_keeps_soft_edges_by_max_and_min() {
    let mut s = rect(10.0, 10.0, 14.5, 12.0); // column 14 is 0.5
    s.grow_by(1, true);
    assert_eq!(s.get(15, 11), 0.5);
    assert_eq!(s.get(14, 11), 1.0);
    let mut s = rect(10.0, 10.0, 14.5, 14.0);
    s.grow_by(1, false);
    assert_eq!(s.get(13, 12), 0.5);
    assert_eq!(s.get(14, 12), 0.0);
}

#[test]
fn half_pixel_edge_is_half_selected() {
    let m = rect(0.0, 0.0, 4.5, 4.0);
    assert_eq!(m.get(4, 1), 0.5);
    assert_eq!(m.get(3, 1), 1.0);
    assert_eq!(m.bounds(), Some((0, 0, 5, 4)));
}

#[test]
fn invert_and_outline() {
    let mut s = rect(2.0, 2.0, 5.0, 4.0);
    assert_eq!(s.outline().len(), 4);
    let mut segs = s.outline();
    segs.sort();
    let mut want = vec![
        [(2, 2), (5, 2)],
        [(2, 4), (5, 4)],
        [(2, 2), (2, 4)],
        [(5, 2), (5, 4)],
    ];
    want.sort();
    assert_eq!(segs, want);
    s.invert(8, 8);
    assert_eq!((s.amount(3, 3), s.amount(0, 0)), (0.0, 1.0));
    assert_eq!(s.amount(8, 0), 0.0, "nothing beyond the canvas");
    assert_eq!(count(&s, |v| v > 0.0), 64 - 6);
    s.invert(8, 8);
    assert_eq!(s, rect(2.0, 2.0, 5.0, 4.0));
}

#[test]
fn outline_of_an_l_shape_and_a_hole() {
    // L shape: 3×3 square minus its top-right 1×1 → 6 segments
    let mut s = rect(0.0, 0.0, 3.0, 3.0);
    s.combine(&rect(2.0, 0.0, 3.0, 1.0), Combine::Subtract);
    assert_eq!(s.outline().len(), 6);
    // a ring (5×5 minus the middle): 4 outer + 4 inner
    let mut r = rect(0.0, 0.0, 5.0, 5.0);
    r.combine(&rect(2.0, 2.0, 3.0, 3.0), Combine::Subtract);
    assert_eq!(r.outline().len(), 8);
    // values below one half are outside
    assert!(rect(0.0, 0.0, 0.4, 1.0).outline().is_empty());
    assert!(Mask::new().outline().is_empty());
}

#[test]
fn invert_of_nothing_selects_the_canvas_and_all_matches_polygon() {
    let mut s = Mask::new();
    s.invert(300, 20);
    assert_eq!(s, Mask::all(300, 20));
    assert_eq!(s.bounds(), Some((0, 0, 300, 20)));
    assert_eq!(count(&s, |v| v == 1.0), 300 * 20);
    // the whole-pixel fast path of `rect` matches the polygon coverage exactly
    for (x0, y0, x1, y1) in [
        (0.0, 0.0, 300.0, 20.0),
        (-3.0, 250.0, 7.0, 270.0),
        (9.0, 9.0, 2.0, 1.0),
    ] {
        let p = polygon(&[[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
        assert_eq!(rect(x0, y0, x1, y1), p, "{x0} {y0} {x1} {y1}");
    }
    assert!(rect(3.0, 3.0, 3.0, 9.0).tiles.is_empty());
}

#[test]
fn lasso_with_and_without_antialiasing() {
    // triangle (0,0)-(20,0)-(0,20): area 200
    let tri = [[0.0, 0.0], [20.0, 0.0], [0.0, 20.0]];
    let aa = polygon_aa(&tri, true);
    assert_eq!(aa, polygon(&tri));
    let total: f32 = aa.tiles.values().flat_map(|t| t.iter()).sum();
    assert!((total - 200.0).abs() < 0.5, "{total}");
    // the diagonal pixels are half covered
    assert!((aa.get(5, 14) - 0.5).abs() < 0.04, "{}", aa.get(5, 14));
    assert_eq!(aa.get(2, 2), 1.0);
    assert!(
        aa.tiles
            .values()
            .flat_map(|t| t.iter())
            .all(|&v| v * 32768.0 == (v * 32768.0).round())
    );
    let hard = polygon_aa(&tri, false);
    assert!(
        hard.tiles
            .values()
            .flat_map(|t| t.iter())
            .all(|&v| v == 0.0 || v == 1.0)
    );
    // a pixel is selected when more than half of it is covered
    for y in 0..20 {
        for x in 0..20 {
            assert_eq!(hard.get(x, y) == 1.0, aa.get(x, y) > 0.5, "({x}, {y})");
        }
    }
    // fewer than three points select nothing
    assert!(polygon(&[[0.0, 0.0], [5.0, 5.0]]).tiles.is_empty());
    // a self-intersecting lasso (bow tie) is filled by non-zero winding
    let bow = polygon(&[[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]]);
    assert_eq!(bow.get(1, 5), 1.0);
    assert_eq!(bow.get(5, 1), 0.0);
}

#[test]
fn to_rgba8_matches_grazysai() {
    for c in [
        [0, 0, 0, 0],
        [255, 0, 0, 255],
        [10, 20, 30, 128],
        [200, 100, 50, 64],
        [7, 7, 7, 254],
    ] {
        assert_eq!(to_rgba8(from_rgba8(c)), c, "{c:?}");
    }
    assert_eq!(to_rgba8([0.5, 0.5, 0.5, 0.0]), [0; 4]);
}

#[test]
fn wand_takes_connected_similar_colour() {
    let mut px = Tiles::new();
    let red = from_rgba8([255, 0, 0, 255]);
    for x in 0..10 {
        put(&mut px, x, 0, red);
        put(&mut px, x, 2, red);
    }
    let m = magic_wand(&px, 10, 3, 3, 0, 0);
    assert_eq!(m.get(9, 0), 1.0);
    assert_eq!(m.get(3, 2), 0.0, "a disconnected strip is not selected");
    assert_eq!(m.get(3, 1), 0.0);
    assert!(
        magic_wand(&px, 10, 3, 10, 0, 0).tiles.is_empty(),
        "click off the canvas"
    );
}

#[test]
fn wand_tolerance_edges_and_8bit_quantization() {
    // row of greys 100, 105, 110, 111 on a 4×1 canvas
    let mut px = Tiles::new();
    for (x, g) in [100u8, 105, 110, 111].into_iter().enumerate() {
        put(&mut px, x as i32, 0, from_rgba8([g, g, g, 255]));
    }
    let sel = |tol: u8| {
        (0..4)
            .map(|x| magic_wand(&px, 4, 1, 0, 0, tol).get(x, 0) > 0.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(sel(4), [true, false, false, false]);
    assert_eq!(
        sel(5),
        [true, true, false, false],
        "a difference equal to the tolerance passes"
    );
    assert_eq!(sel(10), [true, true, true, false]);
    assert_eq!(sel(11), [true, true, true, true]);
    // alpha counts too
    let mut px = Tiles::new();
    put(&mut px, 0, 0, from_rgba8([0, 0, 0, 255]));
    put(&mut px, 1, 0, from_rgba8([0, 0, 0, 250]));
    assert_eq!(magic_wand(&px, 2, 1, 0, 0, 4).get(1, 0), 0.0);
    assert_eq!(magic_wand(&px, 2, 1, 0, 0, 5).get(1, 0), 1.0);
    // colors that differ below 8-bit precision are equal at tolerance 0
    let mut px = Tiles::new();
    put(&mut px, 0, 0, [0.5, 0.5, 0.5, 1.0]);
    put(&mut px, 1, 0, [0.5005, 0.5, 0.5, 1.0]);
    put(&mut px, 2, 0, [0.52, 0.5, 0.5, 1.0]);
    let m = magic_wand(&px, 3, 1, 0, 0, 0);
    assert_eq!((m.get(1, 0), m.get(2, 0)), (1.0, 0.0));
    // transparent with any color data is "clear"
    let empty = magic_wand(&Tiles::new(), 5, 5, 2, 2, 0);
    assert_eq!(empty, Mask::all(5, 5));
}

/// GrazySAI's `magic_wand_matches_a_plain_flood_fill`: on three-color noise
/// the scanline fill finds the same area as a pixel-by-pixel walk.
#[test]
fn magic_wand_matches_a_plain_flood_fill() {
    let (w, h) = (150u32, 110u32);
    let mut px = Tiles::new();
    let mut s = 12345u64;
    let mut kind = vec![0u8; (w * h) as usize];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let k = (s >> 60) as u8 % 3;
            kind[(y as u32 * w + x as u32) as usize] = k;
            put(
                &mut px,
                x,
                y,
                from_rgba8([[10, 10, 10, 255], [200, 30, 30, 255], [12, 12, 12, 255]][k as usize]),
            );
        }
    }
    for (sx, sy, tol) in [(5, 5, 0u8), (70, 40, 5), (149, 109, 3)] {
        let m = magic_wand(&px, w, h, sx, sy, tol);
        let near = |a: u8, b: u8| a == b || (tol >= 2 && a != 1 && b != 1);
        let seed = kind[(sy as u32 * w + sx as u32) as usize];
        let mut seen = vec![false; kind.len()];
        let mut stack = vec![(sx, sy)];
        while let Some((x, y)) = stack.pop() {
            if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                continue;
            }
            let i = (y as u32 * w + x as u32) as usize;
            if seen[i] || !near(kind[i], seed) {
                continue;
            }
            seen[i] = true;
            stack.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
        }
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                assert_eq!(
                    m.get(x, y) != 0.0,
                    seen[(y as u32 * w + x as u32) as usize],
                    "({x}, {y}), seed ({sx}, {sy})"
                );
            }
        }
    }
}

/// GrazySAI's `magic_wand_around_a_small_drawing_matches_a_plain_flood_fill`,
/// rescaled to 256 px tiles: a drawing on a larger empty canvas — the empty
/// space beyond the tiles' box is filled entirely or not at all.
#[test]
fn magic_wand_around_a_small_drawing_matches_a_plain_flood_fill() {
    for (w, h, off) in [(333u32, 257u32, (0, 0)), (900u32, 700u32, (300, 280))] {
        let mut px = Tiles::new();
        let mut s = 99u64;
        for y in 100..180 {
            for x in 150..250 {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                if (s >> 61).is_multiple_of(3) {
                    put(&mut px, x + off.0, y + off.1, from_rgba8([30, 30, 30, 255]));
                }
            }
        }
        // a closed ring: the empty space inside it is not connected to the outside
        for y in 10..60 {
            for x in 10..60 {
                if x == 10 || y == 10 || x == 59 || y == 59 {
                    put(&mut px, x + off.0, y + off.1, from_rgba8([0, 0, 200, 255]));
                }
            }
        }
        let seeds = [
            (300, 240),
            (160, 110),
            (30, 30),
            (10, 10),
            (200, 150),
            (0, 0),
        ];
        for (sx, sy) in seeds
            .map(|(x, y)| (x + off.0, y + off.1))
            .into_iter()
            .chain([(0, 0), (w as i32 - 1, h as i32 - 1)])
        {
            let m = magic_wand(&px, w, h, sx, sy, 0);
            let seed = pixel(&px, sx, sy);
            let mut seen = vec![false; (w * h) as usize];
            let mut stack = vec![(sx, sy)];
            while let Some((x, y)) = stack.pop() {
                if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                    continue;
                }
                let i = (y as u32 * w + x as u32) as usize;
                if seen[i] || pixel(&px, x, y) != seed {
                    continue;
                }
                seen[i] = true;
                stack.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
            }
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    assert_eq!(
                        m.get(x, y) != 0.0,
                        seen[(y as u32 * w + x as u32) as usize],
                        "({x}, {y}), seed ({sx}, {sy})"
                    );
                }
            }
            // nothing is filled beyond the canvas
            assert!(m.tiles.keys().all(|&(kx, ky)| kx >= 0
                && ky >= 0
                && kx * TILE_I32 < w as i32
                && ky * TILE_I32 < h as i32));
            assert_eq!(
                m.bounds().map(|b| b.2 <= w as i32 && b.3 <= h as i32),
                Some(true)
            );
        }
    }
}

/// GrazySAI's `closing_gaps_keeps_fill_inside`: a square frame with a 3 px
/// gap: the plain fill leaks out, the closing fill does not.
#[test]
fn closing_gaps_keeps_fill_inside() {
    let (w, h) = (40u32, 40u32);
    let mut m = Tiles::new();
    for y in 0..40 {
        for x in 0..40 {
            put(&mut m, x, y, from_rgba8([255, 255, 255, 255]));
        }
    }
    for i in 10..30 {
        for (x, y) in [(i, 10), (i, 29), (10, i), (29, i)] {
            if !(x == 29 && (18..21).contains(&y)) {
                put(&mut m, x, y, from_rgba8([0, 0, 0, 255]));
            }
        }
    }
    let nz = |mask: &Mask| count(mask, |v| v > 0.0);
    let leak = magic_wand(&m, w, h, 20, 20, 10);
    assert!(leak.get(2, 2) > 0.0, "without closing the fill leaks");
    let o = WandOptions {
        mode: Default::default(),
        tolerance: 10,
        gap: 2,
        expand: 0,
        omissions: false,
        antialias: false,
    };
    let shut = magic_wand_closing(&m, w, h, 20, 20, o);
    assert_eq!(shut.get(2, 2), 0.0, "with closing it does not leak");
    assert!(
        shut.get(11, 11) > 0.0 && shut.get(28, 28) > 0.0,
        "corners inside are filled up to the line"
    );
    // inside the 18×18 frame everything is filled; into the gap and beyond, at most gap
    assert!((11..29).all(|y| (11..29).all(|x| shut.get(x, y) > 0.0)));
    assert!(
        (18 * 18..=18 * 18 + 3 * 2 + 4).contains(&nz(&shut)),
        "extra: {}",
        nz(&shut) - 18 * 18
    );
    let grown = magic_wand_closing(&m, w, h, 20, 20, WandOptions { expand: 1, ..o });
    assert!(
        grown.get(10, 15) > 0.0 && nz(&grown) > nz(&shut),
        "the margin goes under the line"
    );
    // no options is the plain wand
    let plain = magic_wand_closing(
        &m,
        w,
        h,
        20,
        20,
        WandOptions {
            tolerance: 10,
            ..Default::default()
        },
    );
    assert_eq!(plain, leak);
}

/// GrazySAI's `omissions_fill_faint_tips`: the faint tail of a stroke
/// (opacity ≤ 80 %) next to the filled area is filled, a solid line is not.
#[test]
fn omissions_fill_faint_tips() {
    let (w, h) = (20u32, 20u32);
    let mut m = Tiles::new();
    // a solid line x = 10 and a faint tail at its end: (11..13, 5)
    for y in 5..20 {
        put(&mut m, 10, y, from_rgba8([0, 0, 0, 255]));
    }
    for x in 11..13 {
        put(&mut m, x, 5, from_rgba8([0, 0, 0, 90]));
    }
    let o = WandOptions {
        mode: Default::default(),
        tolerance: 0,
        gap: 0,
        expand: 0,
        omissions: false,
        antialias: false,
    };
    let plain = magic_wand_closing(&m, w, h, 2, 2, o);
    let reduced = magic_wand_closing(
        &m,
        w,
        h,
        2,
        2,
        WandOptions {
            omissions: true,
            ..o
        },
    );
    assert_eq!(plain.get(11, 5), 0.0);
    assert!(
        reduced.get(11, 5) > 0.0 && reduced.get(12, 5) > 0.0,
        "the faint tail is filled"
    );
    assert_eq!(reduced.get(10, 10), 0.0, "the solid line is not");
}

/// GrazySAI's `closing_fill_on_a_huge_canvas_matches_the_whole_canvas_result`,
/// scaled down: the box-of-tiles path (forced by a small dense limit) gives
/// the same result as computing the whole canvas.
#[test]
fn closing_fill_in_the_tile_box_matches_the_whole_canvas_result() {
    // a ring with a 4 px gap and a line, the outline in the middle of a
    // 1100² canvas (tiles 1..=2 on each axis)
    let mut px = Tiles::new();
    for y in 400..600 {
        for x in 400..600 {
            let ring = (x <= 403 || x >= 596 || y <= 403 || y >= 596)
                && !((500..504).contains(&y) && x <= 403);
            if ring || (x == 500 && y > 450 && y < 550) {
                put(&mut px, x, y, from_rgba8([0, 0, 0, 255]));
            }
        }
    }
    let o = WandOptions {
        mode: Default::default(),
        tolerance: 10,
        gap: 3,
        expand: 2,
        omissions: true,
        antialias: false,
    };
    let (w, h) = (1100u32, 1100u32);
    for (sx, sy) in [(450, 450), (50, 50), (1000, 1000), (500, 100)] {
        let whole = magic_wand_closing(&px, w, h, sx, sy, o);
        let boxed = magic_wand_search(&px, (w, h), (sx, sy), o, None, 1 << 19);
        assert_eq!(whole, boxed, "seed ({sx}, {sy})");
        let leaks = whole.get(0, 0) != 0.0;
        assert_eq!(
            boxed.get(1099, 1099) != 0.0,
            leaks,
            "far-away empty space, seed ({sx}, {sy})"
        );
        assert_eq!(
            whole.get(450, 450) != 0.0,
            !leaks,
            "the inside is closed off"
        );
    }
}

/// GrazySAI's `lasso_fill_enclosed_ring_with_gap`: a ring with a gap (as in a
/// live SAI 2026 check): without enclosed areas the whole lasso is filled;
/// with them and gap 0 — nothing (the ring is open); with a gap larger than
/// half the opening — the inside up to the line's outer edge, nothing
/// outside.
#[test]
fn lasso_fill_enclosed_ring_with_gap() {
    let (w, h) = (300u32, 300u32);
    let mut layer = Tiles::new();
    // a solid ring r = 98…102 without an arc of ±15° on the right (gap ≈ 52 px)
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let (dx, dy) = (x as f64 + 0.5 - 150.0, y as f64 + 0.5 - 150.0);
            let r = (dx * dx + dy * dy).sqrt();
            if (98.0..=102.0).contains(&r) && dy.atan2(dx).to_degrees().abs() > 15.0 {
                put(&mut layer, x, y, [0.0, 0.0, 0.0, 1.0]);
            }
        }
    }
    let lasso = polygon(&[[20.0, 20.0], [280.0, 20.0], [280.0, 280.0], [20.0, 280.0]]);
    let half = |m: &Mask| count(m, |v| v > 0.5);
    let plain = lasso_fill(&lasso, &layer, w, h, (20, 20), LassoFill::default());
    assert_eq!(half(&plain), half(&lasso));
    let mut o = LassoFill {
        enclosed: true,
        ..Default::default()
    };
    assert_eq!(
        half(&lasso_fill(&lasso, &layer, w, h, (20, 20), o)),
        0,
        "an open ring is not filled"
    );
    o.gap = 30;
    let m = lasso_fill(&lasso, &layer, w, h, (20, 20), o);
    assert_eq!(m.get(150, 150), 1.0, "inside is filled");
    assert_eq!(m.get(150, 51), 1.0, "the line is covered");
    assert_eq!(m.get(40, 40), 0.0, "outside is empty");
    assert_eq!(m.get(150, 46), 0.0, "beyond the line is empty");
    // the gap is closed at the line's ends: the middle of the gap is filled,
    // far beyond it is not
    assert_eq!(m.get(240, 150), 1.0, "middle of the gap");
    assert_eq!(m.get(262, 150), 0.0, "beyond the gap");
    // "ignore painted": the line is not covered
    o.ignore_painted = true;
    assert_eq!(
        lasso_fill(&lasso, &layer, w, h, (20, 20), o).get(150, 50),
        0.0
    );
}

#[test]
fn lasso_fill_regions_and_dilate() {
    // a closed 20×20 frame of opaque red with a half-transparent dot inside
    let (w, h) = (60u32, 60u32);
    let mut layer = Tiles::new();
    for i in 10..30 {
        for (x, y) in [(i, 10), (i, 29), (10, i), (29, i)] {
            put(&mut layer, x, y, from_rgba8([255, 0, 0, 255]));
        }
    }
    put(&mut layer, 20, 20, from_rgba8([0, 0, 255, 128]));
    // an opaque blue bar crossing the lasso's right edge (x = 50)
    for x in 40..56 {
        put(&mut layer, x, 40, from_rgba8([0, 0, 255, 255]));
    }
    let lasso = rect(0.0, 0.0, 50.0, 50.0);
    let base = LassoFill {
        enclosed: true,
        ..Default::default()
    };
    // transparent: the inside (with the frame), the dot is not fillable but is enclosed
    let m = lasso_fill(&lasso, &layer, w, h, (0, 0), base);
    assert_eq!(
        (m.get(15, 15), m.get(10, 15), m.get(20, 20), m.get(5, 5)),
        (1.0, 1.0, 1.0, 0.0)
    );
    // ignore painted: neither the frame nor the dot
    let m = lasso_fill(
        &lasso,
        &layer,
        w,
        h,
        (0, 0),
        LassoFill {
            ignore_painted: true,
            ..base
        },
    );
    assert_eq!(
        (m.get(15, 15), m.get(10, 15), m.get(20, 20)),
        (1.0, 0.0, 0.0)
    );
    // fuzzy transparency with ignore painted: the dot is filled by its transparency
    let fuzzy = LassoFill {
        region: FillRegion::TransparentFuzzy,
        ignore_painted: true,
        ..base
    };
    let m = lasso_fill(&lasso, &layer, w, h, (0, 0), fuzzy);
    assert!(
        (m.get(20, 20) - (1.0 - 128.0 / 255.0)).abs() < 1e-4,
        "{}",
        m.get(20, 20)
    );
    assert_eq!(m.get(10, 15), 0.0);
    // dilate grows the fill (within the lasso)
    let m = lasso_fill(
        &lasso,
        &layer,
        w,
        h,
        (0, 0),
        LassoFill {
            ignore_painted: true,
            dilate: 1,
            ..base
        },
    );
    assert_eq!((m.get(10, 15), m.get(9, 15)), (1.0, 0.0));
    // opaque region: transparency acts as the "line"; the bar touches the
    // lasso's edge, so it belongs to the outer part and is not filled, while
    // the rest of the lasso is one enclosed piece with opaque pixels in it
    let opaque = LassoFill {
        region: FillRegion::Opaque,
        ..base
    };
    let m = lasso_fill(&lasso, &layer, w, h, (0, 0), opaque);
    assert_eq!((m.get(45, 40), m.get(5, 5), m.get(15, 15)), (0.0, 1.0, 1.0));
    // similar to the seed (the frame's red): the blue bar is not fillable, so
    // it does not open a path from the edge and the whole lasso is filled
    let similar = LassoFill {
        region: FillRegion::Similar,
        ..base
    };
    let m = lasso_fill(&lasso, &layer, w, h, (10, 10), similar);
    assert_eq!((m.get(45, 40), m.get(5, 5)), (1.0, 1.0));
    // without enclosed it is the lasso itself
    assert_eq!(
        lasso_fill(&lasso, &layer, w, h, (0, 0), LassoFill::default()),
        lasso
    );
    // a lasso off the canvas fills nothing
    let off = rect(100.0, 100.0, 120.0, 120.0);
    assert!(
        lasso_fill(&off, &layer, w, h, (0, 0), base)
            .tiles
            .is_empty()
    );
}

#[test]
fn mask_rects_shift_and_bounds_across_tiles() {
    let mut m = Mask::new();
    m.set(-1, -1, 0.25);
    m.set(256, 3, 1.0);
    assert_eq!(m.bounds(), Some((-1, -1, 257, 4)));
    let buf = m.read_rect(-2, -2, 260, 6);
    assert_eq!(buf[260 + 1], 0.25);
    assert_eq!(buf[5 * 260 + 258], 1.0);
    let mut n = Mask::new();
    n.write_rect(-2, -2, 260, 6, &buf);
    n.prune();
    assert_eq!(n, m);
    let s = m.shifted(10, -300);
    assert_eq!((s.get(9, -301), s.get(266, -297)), (0.25, 1.0));
    assert_eq!(s.bounds(), Some((9, -301, 267, -296)));
    assert_eq!(m.shifted(0, 0), m);
    assert_eq!(limit(0.5, 0.5), 0.25);
}

#[test]
fn morph_dense_edges() {
    // shrinking with `outside` = 0 erodes from the buffer edge; with 1 it does not
    let buf = vec![1.0; 25];
    let eroded = morph(buf.clone(), 5, 5, 1, false, 0.0);
    assert_eq!(eroded.iter().filter(|&&v| v == 1.0).count(), 9);
    assert_eq!(morph(buf, 5, 5, 1, false, 1.0), vec![1.0; 25]);
    // grow 2 from a dot: square then cross → a 5×5 diamond-ish (corners cut)
    let mut dot = vec![0.0; 49];
    dot[24] = 1.0;
    let g = morph(dot, 7, 7, 2, true, 0.0);
    assert_eq!(g.iter().filter(|&&v| v == 1.0).count(), 21);
    assert_eq!(g[7 + 1], 0.0, "corner (1, 1) cut");
}
