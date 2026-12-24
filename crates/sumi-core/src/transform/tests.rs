//! Tests for `transform`. Those named after GrazySAI tests are ported from
//! `crates/paint-core/tests/core.rs` (commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9; MIT License, Copyright (c) 2026
//! grazyping; see THIRD-PARTY-NOTICES.md), from document level to the
//! functions underneath.

use super::*;
use crate::selection::{pixel, rect};
use crate::tile::{TILE_I32, TRANSPARENT};

const BLACK: Px = [0.0, 0.0, 0.0, 1.0];

fn put(t: &mut Tiles, x: i32, y: i32, p: Px) {
    t.entry(tile_key(x, y))
        .or_insert_with(Tile::transparent)
        .set(
            x.rem_euclid(TILE_I32) as usize,
            y.rem_euclid(TILE_I32) as usize,
            p,
        );
}

fn square(t: &mut Tiles, x0: i32, y0: i32, x1: i32, y1: i32, p: Px) {
    for y in y0..y1 {
        for x in x0..x1 {
            put(t, x, y, p);
        }
    }
}

fn close(a: Px, b: Px, eps: f32) -> bool {
    (0..4).all(|c| (a[c] - b[c]).abs() <= eps)
}

/// GrazySAI's `moving_a_layer_and_a_selected_part`.
#[test]
fn moving_a_layer_and_a_selected_part() {
    let mut l = Tiles::new();
    square(&mut l, 0, 0, 10, 10, BLACK);
    square(&mut l, 30, 0, 40, 10, BLACK);
    // the whole layer 5 to the right
    let m = shift_pixels(&l, &Mask::new(), 5, 0);
    assert_eq!(pixel(&m.tiles, 2, 5), TRANSPARENT);
    assert_eq!(pixel(&m.tiles, 12, 5), BLACK);
    assert!(m.mask.tiles.is_empty());
    assert_eq!(m.touched, vec![(0, 0)]);
    // only the selected left square — 10 down, with the selection
    let sel = rect(0.0, 0.0, 20.0, 10.0);
    let m = shift_pixels(&l, &sel, 0, 10);
    assert_eq!(pixel(&m.tiles, 2, 5), TRANSPARENT);
    assert_eq!(pixel(&m.tiles, 2, 15), BLACK);
    assert_eq!(
        pixel(&m.tiles, 32, 5),
        BLACK,
        "the unselected part stayed in place"
    );
    assert_eq!(m.mask.bounds(), Some((0, 10, 20, 20)));
    // the source is untouched (the caller keeps it for undo)
    assert_eq!(pixel(&l, 2, 5), BLACK);
}

#[test]
fn shift_across_tiles_partial_selection_and_overlap() {
    let red: Px = [1.0, 0.0, 0.0, 1.0];
    let mut l = Tiles::new();
    put(&mut l, 250, 3, red);
    put(&mut l, 255, 3, BLACK);
    // to negative coordinates and over a tile edge
    let m = shift_pixels(&l, &Mask::new(), -251, 260);
    assert_eq!(pixel(&m.tiles, -1, 263), red);
    assert_eq!(pixel(&m.tiles, 4, 263), BLACK);
    assert_eq!(m.touched, vec![(-1, 1), (0, 0), (0, 1)]);
    assert_eq!(m.tiles.len(), 2);
    // a half-selected pixel: half stays, half moves
    let mut sel = Mask::new();
    sel.set(250, 3, 0.5);
    let m = shift_pixels(&l, &sel, 1, 0);
    assert!(close(pixel(&m.tiles, 250, 3), [0.5, 0.0, 0.0, 0.5], 1e-6));
    assert!(close(pixel(&m.tiles, 251, 3), [0.5, 0.0, 0.0, 0.5], 1e-6));
    assert_eq!(pixel(&m.tiles, 255, 3), BLACK, "unselected");
    assert_eq!(m.mask.get(251, 3), 0.5);
    // the moved part is laid over what stays: red onto the black pixel
    let mut sel = Mask::new();
    sel.set(250, 3, 1.0);
    let m = shift_pixels(&l, &sel, 5, 0);
    assert_eq!(pixel(&m.tiles, 255, 3), red);
    assert_eq!(pixel(&m.tiles, 250, 3), TRANSPARENT);
    // a selection over nothing moves nothing but the selection
    let far = rect(1000.0, 1000.0, 1010.0, 1010.0);
    let m = shift_pixels(&l, &far, 3, 3);
    assert_eq!(m.tiles, l);
    assert!(m.touched.is_empty());
    assert_eq!(m.mask.bounds(), Some((1003, 1003, 1013, 1013)));
}

#[test]
fn identity_transforms_are_exact() {
    let mut l = Tiles::new();
    for y in 0..20 {
        for x in 0..30 {
            let a = ((x * 7 + y * 3) % 11) as f32 / 10.0;
            put(&mut l, x + 240, y + 250, [a * 0.3, a * 0.6, a, a]);
        }
    }
    l.retain(|_, t| !t.is_empty());
    let id = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    for mode in Mode::ALL {
        let m = transform_pixels(&l, &Mask::new(), id, mode);
        for y in 245..275 {
            for x in 235..275 {
                let (a, b) = (pixel(&m.tiles, x, y), pixel(&l, x, y));
                assert!(close(a, b, 1e-6), "{mode:?} ({x}, {y}): {a:?} vs {b:?}");
            }
        }
        // with a fully selected area the result is the same, and so is the mask
        let sel = rect(235.0, 245.0, 275.0, 275.0);
        let m = transform_pixels(&l, &sel, id, mode);
        for y in 245..275 {
            for x in 235..275 {
                assert!(
                    close(pixel(&m.tiles, x, y), pixel(&l, x, y), 1e-6),
                    "{mode:?} sel ({x}, {y})"
                );
            }
        }
        assert_eq!(m.mask, sel, "{mode:?}");
    }
    // free deform with an identity quad, and perspective mix
    let w = Warp::Quad {
        src: [240.0, 250.0, 270.0, 270.0],
        quad: [
            [240.0, 250.0],
            [270.0, 250.0],
            [270.0, 270.0],
            [240.0, 270.0],
        ],
        perspective: 0.3,
    };
    let m = warp_pixels(&l, &Mask::new(), w, Mode::Bilinear);
    for y in 250..270 {
        for x in 240..270 {
            assert!(
                close(pixel(&m.tiles, x, y), pixel(&l, x, y), 1e-4),
                "quad ({x}, {y})"
            );
        }
    }
}

/// GrazySAI's `transform_scales_and_rotates_a_layer`.
#[test]
fn transform_scales_and_rotates_a_layer() {
    let mut l = Tiles::new();
    square(&mut l, 10, 10, 20, 20, BLACK);
    // ×2 around (10, 10)
    let m = transform_pixels(
        &l,
        &Mask::new(),
        [2.0, 0.0, -10.0, 0.0, 2.0, -10.0],
        Mode::Bilinear,
    );
    assert!(pixel(&m.tiles, 28, 28)[3] > 0.999);
    assert_eq!(pixel(&m.tiles, 32, 15)[3], 0.0);
    // 90° around (40, 40): the square 10..20 goes to x 60..70, y 10..20
    let m = transform_pixels(
        &l,
        &Mask::new(),
        [0.0, -1.0, 80.0, 1.0, 0.0, 0.0],
        Mode::Bicubic,
    );
    assert!(pixel(&m.tiles, 65, 15)[3] > 0.999);
    assert_eq!(pixel(&m.tiles, 15, 15)[3], 0.0);
}

#[test]
fn rotation_and_flip_move_known_pixels() {
    let colors: [Px; 3] = [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
    ];
    let mut l = Tiles::new();
    put(&mut l, 10, 10, colors[0]);
    put(&mut l, 12, 10, colors[1]);
    put(&mut l, 10, 13, colors[2]);
    // clockwise 90° about the point (0, 0): (x, y) → (−y, x); the pixel
    // [x, x+1) maps to [−y−1, −y)
    let cw = [0.0, -1.0, 0.0, 1.0, 0.0, 0.0];
    for mode in Mode::ALL {
        let m = transform_pixels(&l, &Mask::new(), cw, mode);
        assert!(close(pixel(&m.tiles, -11, 10), colors[0], 1e-5), "{mode:?}");
        assert!(close(pixel(&m.tiles, -11, 12), colors[1], 1e-5), "{mode:?}");
        assert!(close(pixel(&m.tiles, -14, 10), colors[2], 1e-5), "{mode:?}");
        let total: f32 = m
            .tiles
            .values()
            .flat_map(|t| t.to_f32())
            .map(|p| p[3])
            .sum();
        assert!((total - 3.0).abs() < 1e-4, "{mode:?} {total}");
    }
    // horizontal flip about x = 20: [x, x+1) → [39 − x, 40 − x)
    let m = transform_pixels(
        &l,
        &Mask::new(),
        [-1.0, 0.0, 40.0, 0.0, 1.0, 0.0],
        Mode::Nearest,
    );
    assert_eq!(pixel(&m.tiles, 29, 10), colors[0]);
    assert_eq!(pixel(&m.tiles, 27, 10), colors[1]);
    assert_eq!(pixel(&m.tiles, 29, 13), colors[2]);
    assert_eq!(m.touched, vec![(0, 0)]);
}

#[test]
fn scaling_uses_the_resample_mode() {
    // a 1 px checkerboard 8×8 scaled ×2
    let mut l = Tiles::new();
    for y in 0..8 {
        for x in 0..8 {
            put(
                &mut l,
                x,
                y,
                if (x + y) % 2 == 0 { BLACK } else { [1.0; 4] },
            );
        }
    }
    let s = [2.0, 0.0, 0.0, 0.0, 2.0, 0.0];
    let near = transform_pixels(&l, &Mask::new(), s, Mode::Nearest);
    // nearest: 2×2 blocks, exact colors
    for y in 0..16 {
        for x in 0..16 {
            assert_eq!(
                pixel(&near.tiles, x, y),
                pixel(&l, x / 2, y / 2),
                "({x}, {y})"
            );
        }
    }
    let mut results = Vec::new();
    for mode in Mode::ALL {
        let m = transform_pixels(&l, &Mask::new(), s, mode);
        results.push(pixel(&m.tiles, 5, 6));
        if mode != Mode::Nearest {
            // smooth modes blend the neighbours: an inner pixel is neither
            // black nor white
            let p = pixel(&m.tiles, 5, 6);
            assert!(p[0] > 0.01 && p[0] < 0.99, "{mode:?} {p:?}");
        }
        // and it matches the resampler sampling the same mapping directly
        let src = crate::selection::read_pixels(&l, 0, 0, 8, 8);
        let direct = crate::resample::affine(
            &src,
            8,
            8,
            [0.5, 0.0, 0.0, 0.0, 0.5, 0.0],
            0,
            0,
            16,
            16,
            mode,
        );
        for y in 0..16 {
            for x in 0..16 {
                assert!(
                    close(
                        pixel(&m.tiles, x, y),
                        direct[(y * 16 + x) as usize],
                        0.5 / 32768.0 + 1e-6
                    ),
                    "{mode:?} ({x}, {y})"
                );
            }
        }
    }
    // the modes differ from each other
    for i in 1..results.len() {
        assert_ne!(results[i], results[i - 1]);
    }
}

#[test]
fn transformed_selection_moves_the_selected_part_only() {
    let mut l = Tiles::new();
    square(&mut l, 0, 0, 10, 10, BLACK);
    square(&mut l, 30, 0, 40, 10, BLACK);
    let sel = rect(0.0, 0.0, 10.0, 10.0);
    // move the selected square by (50, 20) with a pure translation
    let m = transform_pixels(&l, &sel, [1.0, 0.0, 50.0, 0.0, 1.0, 20.0], Mode::Bicubic);
    assert_eq!(pixel(&m.tiles, 5, 5), TRANSPARENT);
    assert!(close(pixel(&m.tiles, 55, 25), BLACK, 1e-6));
    assert_eq!(pixel(&m.tiles, 35, 5), BLACK);
    assert_eq!(m.mask.bounds(), Some((50, 20, 60, 30)));
    assert_eq!(m.mask.get(55, 25), 1.0);
    // a singular matrix changes nothing
    let m = transform_pixels(&l, &sel, [0.0; 6], Mode::Bicubic);
    assert_eq!(
        (m.tiles == l, m.mask == sel, m.touched.is_empty()),
        (true, true, true)
    );
    // an empty layer without a selection: nothing to move
    let m = transform_pixels(
        &Tiles::new(),
        &Mask::new(),
        [2.0, 0.0, 0.0, 0.0, 2.0, 0.0],
        Mode::Bicubic,
    );
    assert!(m.tiles.is_empty() && m.touched.is_empty());
}

/// GrazySAI's `free_deform_maps_corners_to_a_quad`.
#[test]
fn free_deform_maps_corners_to_a_quad() {
    let mut l = Tiles::new();
    square(&mut l, 10, 10, 30, 30, BLACK);
    // the square 10..30 → a trapezoid: top 10..30, bottom 0..60 at y = 50
    let to_unit = [1.0 / 20.0, 0.0, -0.5, 0.0, 1.0 / 20.0, -0.5, 0.0, 0.0, 1.0];
    let h = mul3(
        square_to_quad([[10.0, 10.0], [30.0, 10.0], [60.0, 50.0], [0.0, 50.0]]),
        to_unit,
    );
    let w = Warp::Projective(h);
    let (x, y) = w.apply(30.0, 30.0);
    assert!((x - 60.0).abs() < 1e-9 && (y - 50.0).abs() < 1e-9);
    let m = warp_pixels(&l, &Mask::new(), w, Mode::Bilinear);
    assert!(pixel(&m.tiles, 20, 12)[3] > 0.99);
    assert!(
        pixel(&m.tiles, 6, 44)[3] > 0.99,
        "the bottom is stretched to the left"
    );
    assert_eq!(pixel(&m.tiles, 5, 12)[3], 0.0);
    // the same through `Warp::Quad` at full perspective
    let q = Warp::Quad {
        src: [10.0, 10.0, 30.0, 30.0],
        quad: [[10.0, 10.0], [30.0, 10.0], [60.0, 50.0], [0.0, 50.0]],
        perspective: 1.0,
    };
    let mq = warp_pixels(&l, &Mask::new(), q, Mode::Bilinear);
    for y in 0..60 {
        for x in 0..70 {
            assert!(
                close(pixel(&mq.tiles, x, y), pixel(&m.tiles, x, y), 1e-5),
                "({x}, {y})"
            );
        }
    }
}

/// GrazySAI's `free_deform_blends_bilinear_and_perspective_like_sai`.
#[test]
fn free_deform_blends_bilinear_and_perspective_like_sai() {
    // Drag corner (1062, 258) of the frame 739..1062 × 258..561 to (960, 320).
    let quad = [
        [739.0, 258.0],
        [960.0, 320.0],
        [1062.0, 561.0],
        [739.0, 561.0],
    ];
    let w = |p: f64| Warp::Quad {
        src: [739.0, 258.0, 1062.0, 561.0],
        quad,
        perspective: p,
    };
    // bilinear: the frame's middle is the mean of the corners
    let (x, y) = w(0.0).apply(900.5, 409.5);
    assert!((x - 875.0).abs() < 1e-9 && (y - 425.0).abs() < 1e-9);
    // the grid line y = 410 crosses column x = 800 (SAI: 417.0 / 409.0 / 400.5 / 392.5 / 383.5)
    for (p, want) in [
        (0.0, 417.0),
        (0.25, 409.0),
        (0.5, 400.5),
        (0.75, 392.5),
        (1.0, 383.5),
    ] {
        let (mut lo, mut hi) = (739.0, 1062.0);
        for _ in 0..60 {
            let m = (lo + hi) / 2.0;
            if w(p).apply(m, 410.0).0 < 800.0 {
                lo = m
            } else {
                hi = m
            }
        }
        let y = w(p).apply(lo, 410.0).1;
        assert!(
            (y - want).abs() < 1.0,
            "perspective {p}: {y} instead of {want}"
        );
    }
    let id = Warp::Quad {
        src: [0.0, 0.0, 10.0, 10.0],
        quad: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
        perspective: 0.3,
    };
    let (x, y) = id.apply(3.0, 7.0);
    assert!((x - 3.0).abs() < 1e-9 && (y - 7.0).abs() < 1e-9);
}

#[test]
fn quad_inverse_inverts_the_blended_mapping() {
    let quad = [
        [739.0, 258.0],
        [960.0, 320.0],
        [1062.0, 561.0],
        [739.0, 561.0],
    ];
    for p in [0.0, 0.4, 1.0] {
        let w = Warp::Quad {
            src: [739.0, 258.0, 1062.0, 561.0],
            quad,
            perspective: p,
        };
        let inv = w.inverse().unwrap();
        for (sx, sy) in [(750.0, 270.0), (900.0, 400.0), (1050.0, 550.0)] {
            let (dx, dy) = w.apply(sx, sy);
            let (bx, by) = inv(dx, dy).unwrap();
            assert!(
                (bx - sx).hypot(by - sy) < 0.01,
                "p {p}: ({sx}, {sy}) → ({bx}, {by})"
            );
        }
    }
}

#[test]
fn stationary_tiles_match_per_pixel_cut() {
    let mut src = random_tiles();
    let flat = Tile::filled([0.5; 4]);
    src.insert((2, 0), flat.clone());
    src.insert((2, 1), flat.clone());
    src.insert((2, 2), Tile::transparent());
    for sel in [Mask::new(), crate::selection::rect(-4., 1., 19.5, 260.)] {
        let mut expected = Tiles::new();
        for (&key, t) in &src {
            let Some(amounts) = sel.limit_tile(key) else {
                continue;
            };
            for (i, (&p, &amount)) in t.raw().iter().zip(amounts).enumerate() {
                let keep = 1.0 - amount;
                if keep > 0.0 && p[3] > 0 {
                    expected
                        .entry(key)
                        .or_insert_with(Tile::transparent)
                        .put(i, expand(p).map(|c| c * keep));
                }
            }
        }
        let mut got = kept(&src, &sel);
        assert_eq!(got, expected);
        if let Some(tile) = got.get_mut(&(2, 0)) {
            assert!(tile.shares_pixels(&flat));
            tile.put(0, [1.0; 4]);
            assert_eq!(src[&(2, 0)], flat);
            assert_eq!(got[&(2, 1)], flat);
        }
    }
}

fn random_tiles() -> Tiles {
    let mut l = Tiles::new();
    let mut seed = 0x9e37_79b9_u32;
    for key in [(0, 0), (1, 0), (0, 1), (3, 2), (-1, 0)] {
        let mut t = Tile::transparent();
        for p in t.raw_mut() {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let a = (seed % 40000) as u16;
            let c = |k: u32| ((seed >> k) % 36000) as u16;
            *p = match seed % 7 {
                0 => [0; 4],
                1 => [c(3), c(5), c(7), 0],
                _ => [c(3).min(a), c(5), c(7).min(a), a],
            };
        }
        l.insert(key, t);
    }
    l
}

/// Moving the whole layer copies stored pixels: the same as compositing
/// them one by one, for every offset (within a tile, across tiles,
/// negative), odd pixels (transparent with color, color above alpha)
/// included.
#[test]
fn whole_layer_moves_match_the_per_pixel_path() {
    let l = random_tiles();
    for (dx, dy) in [
        (0, 0),
        (5, 0),
        (-3, 7),
        (256, -256),
        (-251, 260),
        (300, 513),
        (1, -1),
    ] {
        let fast = shift_pixels(&l, &Mask::new(), dx, dy);
        let slow = shift_slow(&l, &Mask::new(), dx, dy);
        assert_eq!(fast.touched, slow.touched, "{dx},{dy}");
        let mut keys: Vec<_> = slow.tiles.keys().copied().collect();
        keys.sort_unstable();
        let mut fast_keys: Vec<_> = fast.tiles.keys().copied().collect();
        fast_keys.sort_unstable();
        assert_eq!(fast_keys, keys, "{dx},{dy}");
        for k in keys {
            assert!(
                fast.tiles[&k].raw() == slow.tiles[&k].raw(),
                "{dx},{dy} tile {k:?}"
            );
        }
    }
}

#[test]
fn selected_moves_match_the_per_pixel_path() {
    let mut src = random_tiles();
    src.insert((1, 1), Tile::filled([0.25; 4]));
    let mut hidden = Tile::transparent();
    hidden.raw_mut()[0] = [u16::MAX, 1, 2, 0];
    src.insert((2, 0), hidden);

    let mut feather = Mask::new();
    for y in 229..283 {
        for x in -16..=287 {
            feather.set(x, y, (x + 16) as f32 / 303.0);
        }
    }
    feather.set(254, 255, f32::EPSILON / 8.0); // 1 - k rounds to exactly 1
    feather.set(255, 255, 1.0 - f32::EPSILON);
    feather.set(256, 255, -0.0);
    // A nonempty tile map can still have zero coverage everywhere.
    let mut zero = Mask::new();
    zero.set(0, 0, 0.0);
    for (name, mask) in [
        ("inside", rect(35.0, 53.0, 160.0, 200.0)),
        ("across", rect(-33.0, -9.0, 514.0, 330.0)),
        ("feather", feather),
        ("outside", rect(1500.0, 10.0, 1540.0, 37.0)),
        ("zero", zero),
    ] {
        for (dx, dy) in [
            (0, 0),
            (5, 0),
            (0, -7),
            (37, -21),
            (256, -512),
            (-251, 260),
            (300, 513),
        ] {
            let fast = shift_pixels(&src, &mask, dx, dy);
            let slow = shift_slow(&src, &mask, dx, dy);
            assert_moved_bits(&fast, &slow, &format!("{name} ({dx},{dy})"));
        }
    }
}

fn assert_moved_bits(fast: &Moved, slow: &Moved, case: &str) {
    assert_eq!(fast.touched, slow.touched, "{case}");
    assert_eq!(fast.tiles.len(), slow.tiles.len(), "{case}");
    for (key, expected) in &slow.tiles {
        assert!(
            fast.tiles[key].raw() == expected.raw(),
            "{case} tile {key:?}"
        );
    }
    assert_eq!(fast.mask.tiles.len(), slow.mask.tiles.len(), "{case}");
    for (key, expected) in &slow.mask.tiles {
        let actual = &fast.mask.tiles[key];
        assert_eq!(actual.len(), expected.len(), "{case} mask {key:?}");
        assert!(
            actual
                .iter()
                .zip(expected.iter())
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "{case} mask {key:?}"
        );
    }
}

#[test]
fn warps_match_original_core_in_every_mode() {
    use crate::gridwarp::{self, GridKind, GridWarp};

    // Crop the random tiles around a four-tile corner (one quadrant missing).
    let random = random_tiles();
    let mut src = Tiles::new();
    for y in 240..272 {
        for x in -16..16 {
            let key = tile_key(x, y);
            if let Some(t) = random.get(&key) {
                let i = y.rem_euclid(TILE_I32) as usize * TILE + x.rem_euclid(TILE_I32) as usize;
                src.entry(key).or_insert_with(Tile::transparent).raw_mut()[i] = t.raw()[i];
            }
        }
    }
    src.insert((2, -1), Tile::transparent()); // pruning is observable in touched
    let mut feather = Mask::new();
    for y in 244..274 {
        for x in -14..20 {
            feather.set(x, y, (x + 14) as f32 / 33.0);
        }
    }
    feather.set(-1, 255, -0.0);
    feather.set(0, 256, 0.5 / f32::from(tile::ONE));
    let warps = [
        Warp::Affine([1., 0., 0.375, 0., 1., -1.625]),
        Warp::Affine(scale_rotate_matrix((1., 1.), 13., (0., 0.), (0., 256.))),
        Warp::Affine(scale_rotate_matrix((0.73, 1.4), 0., (0., 0.), (0., 256.))),
        Warp::Projective([1., 0.02, -5., 0.1, 1., 3., 0.002, 0.0003, 1.]),
        Warp::Quad {
            src: [-16., 240., 16., 272.],
            quad: [[-13., 242.], [17., 238.], [22., 270.], [-15., 276.]],
            perspective: 0.4,
        },
    ];
    // A sheared Mesh with 4-pixel raster cells. Its inverse and the triangle
    // barycentrics are dyadic, so the analytic reference is exact even at
    // kernel table boundaries. The offset keeps centers off the outer edges.
    let mut mesh = GridWarp::new([-16., 240., 16., 272.], 2, 2, GridKind::Mesh);
    for p in &mut mesh.points {
        p[0] += 5.125 + 0.5 * (p[1] - 240.);
    }
    let grid_back = |x: f64, y: f64| {
        let sx = x - 5.125 - 0.5 * (y - 240.);
        ((-16.0..16.0).contains(&sx) && (240.0..272.0).contains(&y)).then_some((sx, y))
    };
    let bounds = (-16, 240, 16, 272);
    let dest = (-12, 239, 39, 273);
    // Two overlapping inverse maps exercise both the second color over and
    // the second mask maximum used when a grid fold is blended.
    let fold = |x: f64, y: f64| (x > 0.).then_some((10.25 - x, y - 1.75));
    for (name, mask) in [
        ("whole", Mask::new()),
        ("hard", rect(-8., 248., 11., 268.)),
        ("feather", feather),
    ] {
        for mode in Mode::ALL {
            for warp in warps {
                let fast = warp_pixels(&src, &mask, warp, mode);
                let slow = warp_pixels_with(&src, &mask, warp, mode, warp_core_reference);
                assert_moved_bits(&fast, &slow, &format!("{name} {mode:?} {warp:?}"));
            }
            let fast = gridwarp::warp_pixels(&src, &mask, &mesh, mode);
            let slow = warp_core_reference(&src, &mask, bounds, dest, mode, &[&grid_back]);
            assert_moved_bits(&fast, &slow, &format!("{name} {mode:?} mesh"));
            let layers: &[&BackMap] = &[&grid_back, &fold];
            let fast = warp_core(&src, &mask, bounds, dest, mode, layers);
            let slow = warp_core_reference(&src, &mask, bounds, dest, mode, layers);
            assert_moved_bits(&fast, &slow, &format!("{name} {mode:?} fold"));
        }
    }
}

#[test]
fn large_warps_match_across_worker_and_tile_boundaries() {
    let src = random_tiles();
    let mut sel = rect(-217., 95., 302., 473.);
    sel.set(255, 256, 0.5);
    let matrix = scale_rotate_matrix((1., 1.), 10., (7.5, -3.25), (64., 130.));
    for mask in [Mask::new(), sel] {
        for mode in [Mode::Nearest, Mode::Bilinear] {
            let fast = transform_pixels(&src, &mask, matrix, mode);
            let slow = transform_pixels_reference(&src, &mask, matrix, mode);
            assert_moved_bits(&fast, &slow, &format!("large rotation {mode:?}"));
        }
    }
}

#[test]
fn warp_write_matches_tile_allocation_before_pruning() {
    let dest = (-11, -7, 528, 280);
    let (w, h) = (539, 287);
    let mut data = vec![TRANSPARENT; w * h];
    data[0] = [1., 0., 0., 0.]; // allocates a tile, then quantizes to transparent
    data[17 * w + 270] = [0.125, 1., 2., 0.25];
    let mut reference = Tiles::from_iter([
        ((0, 0), Tile::filled(BLACK)), // cleared but still present before pruning
        ((2, 1), Tile::filled(BLACK)), // partially overwritten
        ((3, -1), Tile::filled(BLACK)), // outside the rectangle
    ]);
    let mut actual = reference.clone();
    write_pixels(&mut reference, dest.0, dest.1, w, h, &data);
    write_warp_pixels(&mut actual, dest, &data);
    assert_eq!(actual, reference);
}

fn reference_warp_core(
    src: &Tiles,
    sel: &Mask,
    bounds @ (x0, y0, x1, y1): Bounds,
    dest @ (dx0, dy0, dx1, dy1): Bounds,
    mode: Mode,
    layers: &[&BackMap<'_>],
) -> Moved {
    let whole = sel.tiles.is_empty();
    let (sw, sh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let (dw, dh) = ((dx1 - dx0) as usize, (dy1 - dy0) as usize);
    let amounts = (!whole).then(|| sel.read_rect(x0, y0, sw, sh));
    let part = read_warp_pixels(src, bounds, amounts.as_deref());
    let mpart = amounts.map(|a| a.into_iter().map(|v| [v; 4]).collect::<Vec<_>>());
    let sample = |pixels: &[Px], inverse: &BackMap<'_>| {
        let back = |x, y| inverse(x, y).map(|(sx, sy)| (sx - x0 as f64, sy - y0 as f64));
        crate::resample::reference_sample_map(pixels, sw, sh, dx0, dy0, dw, dh, mode, back)
    };

    let mut out = if whole { Tiles::new() } else { kept(src, sel) };
    let mut layers = layers.iter();
    let mut dout = if whole && let Some(&first) = layers.next() {
        // Over transparent, the clamped source survives if alpha > 0.
        // Smooth kernels already clamp to premultiplied RGBA. Nearest
        // can return any raw channel, including hidden RGB at zero alpha.
        let mut moved = sample(&part, first);
        if mode == Mode::Nearest {
            for_row_bands(&mut moved, dw, |_, band| {
                for p in band {
                    *p = if p[3] > 0.0 {
                        p.map(|c| c.clamp(0.0, 1.0))
                    } else {
                        tile::TRANSPARENT
                    };
                }
            });
        }
        moved
    } else {
        read_warp_pixels(&out, dest, None)
    };
    let mut dmask = if whole {
        Vec::new()
    } else {
        vec![0.0_f32; dw * dh]
    };
    for &inverse in layers {
        let moved = sample(&part, inverse);
        for_row_bands(&mut dout, dw, |row, band| {
            for (d, &p) in band.iter_mut().zip(&moved[row * dw..]) {
                if p[3] > 0.0 {
                    *d = over(p.map(|c| c.clamp(0.0, 1.0)), *d);
                }
            }
        });
        if let Some(mpart) = &mpart {
            let mmask = sample(mpart, inverse);
            for_row_bands(&mut dmask, dw, |row, band| {
                for (d, p) in band.iter_mut().zip(&mmask[row * dw..]) {
                    *d = d.max(quantize(p[3]));
                }
            });
        }
    }
    write_warp_pixels(&mut out, dest, &dout);
    let mut mask = Mask::new();
    if !whole {
        mask.write_rect(dx0, dy0, dw, dh, &dmask);
    }
    out.retain(|_, t| !t.is_empty());
    mask.prune();
    Moved::new(src, out, mask)
}

#[test]
fn perf_transform_matches_original() {
    use crate::selection::perf_tests::Rng;
    let mut rng = Rng::new(0x97948ae);
    for case in 0..260 {
        let (w, h) = (1 + rng.next(21) as i32, 1 + rng.next(15) as i32);
        let (ox, oy) = if case % 3 == 0 { (-3, 252) } else { (2, 3) };
        let mut layer = Tiles::new();
        let mut mask = Mask::new();
        let solid = rng.pixel();
        for y in 0..h {
            for x in 0..w {
                let p = if case % 4 == 0 { solid } else { rng.pixel() };
                put(&mut layer, ox + x, oy + y, p);
                if case % 3 != 0 {
                    mask.set(
                        ox + x,
                        oy + y,
                        if case % 3 == 1 {
                            1.0
                        } else {
                            rng.next(32769) as f32 / 32768.0
                        },
                    );
                }
            }
        }
        put(&mut layer, ox - 1, oy - 1, BLACK);
        let m = scale_rotate_matrix(
            (
                (f64::from(rng.next(300)) + 12.) / 100. * if case % 7 == 0 { -1. } else { 1. },
                (f64::from(rng.next(300)) + 12.) / 100.,
            ),
            f64::from(rng.next(361)) - 180.,
            (0.35, -1.75),
            (f64::from(ox), f64::from(oy)),
        );
        let mode = Mode::ALL[case % 5];
        let old = warp_pixels_with(&layer, &mask, Warp::Affine(m), mode, reference_warp_core);
        let new = transform_pixels(&layer, &mask, m, mode);
        assert_moved_bits(&new, &old, &format!("case {case}"));
    }
}

#[test]
fn perf_transform_max_side_strip_matches_original() {
    let last = crate::document::MAX_SIDE as i32 - 1;
    let mut src = Tiles::new();
    put(&mut src, 0, 0, BLACK);
    put(&mut src, last, 0, [0.125, 0.25, 0.375, 0.5]);
    let mut mask = Mask::new();
    mask.set(0, 0, 1.0);
    mask.set(last, 0, 0.5);
    let m = [0.001, 0.0, 0.25, 0.0, 1.0, 0.0];
    let old = warp_pixels_with(
        &src,
        &mask,
        Warp::Affine(m),
        Mode::Nearest,
        reference_warp_core,
    );
    let new = transform_pixels(&src, &mask, m, Mode::Nearest);
    assert_moved_bits(&new, &old, "maximum width");
}
