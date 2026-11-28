//! Tests for the transform drag preview: at level 0 it is the exact warp
//! (nearest bit for bit, bilinear within rounding when not shrinking); at
//! higher levels whole blocks share one sample.

use super::*;
use crate::gridwarp::GridKind;
use crate::selection::rect;
use crate::transform::{Moved, scale_rotate_matrix, warp_pixels};

const CANVAS: (u32, u32) = (1024, 768);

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

fn solid(x0: i32, y0: i32, x1: i32, y1: i32, p: Px) -> Tiles {
    let mut t = Tiles::new();
    for y in y0..y1 {
        for x in x0..x1 {
            t.entry(tile_key(x, y))
                .or_insert_with(Tile::transparent)
                .set(
                    x.rem_euclid(TILE_I32) as usize,
                    y.rem_euclid(TILE_I32) as usize,
                    p,
                );
        }
    }
    t
}

/// The layer the preview shows: replacement tiles where touched, the
/// source elsewhere.
fn shown(src: &Tiles, f: &DragFrame, key: TileKey) -> Tile {
    if f.touched.binary_search(&key).is_ok() {
        f.tiles.get(&key).cloned().unwrap_or_else(Tile::transparent)
    } else {
        src.get(&key).cloned().unwrap_or_else(Tile::transparent)
    }
}

/// Largest channel difference (u16 units) inside the canvas.
fn max_delta(src: &Tiles, exact: &Moved, f: &DragFrame) -> u16 {
    let mut keys: Vec<TileKey> = exact
        .tiles
        .keys()
        .chain(f.tiles.keys())
        .chain(src.keys())
        .copied()
        .filter(|&(x, y)| {
            x >= 0 && y >= 0 && x * TILE_I32 < CANVAS.0 as i32 && y * TILE_I32 < CANVAS.1 as i32
        })
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let mut worst = 0;
    for k in keys {
        let a = exact
            .tiles
            .get(&k)
            .cloned()
            .unwrap_or_else(Tile::transparent);
        let b = shown(src, f, k);
        for (i, (p, q)) in a.raw().iter().zip(b.raw()).enumerate() {
            let (x, y) = (
                k.0 * TILE_I32 + (i % TILE) as i32,
                k.1 * TILE_I32 + (i / TILE) as i32,
            );
            if x >= CANVAS.0 as i32 || y >= CANVAS.1 as i32 {
                continue;
            }
            for c in 0..4 {
                worst = worst.max(p[c].abs_diff(q[c]));
            }
        }
    }
    worst
}

fn drag(src: &Tiles, sel: &Mask, target: DragTarget<'_>, level: u32, mode: Mode) -> DragFrame {
    let bounds = source_bounds(src, sel, target).unwrap();
    DragSource::new(src, sel, bounds).render(target, level, mode, CANVAS)
}

#[test]
fn level_follows_the_zoom() {
    assert_eq!(level_for_zoom(2.0), 0);
    assert_eq!(level_for_zoom(1.0), 0);
    assert_eq!(level_for_zoom(0.75), 0);
    assert_eq!(level_for_zoom(0.5), 1);
    assert_eq!(level_for_zoom(0.3), 1);
    assert_eq!(level_for_zoom(0.25), 2);
    assert_eq!(level_for_zoom(0.01), MAX_LEVEL);
    assert_eq!(level_for_zoom(0.0), 0);
    assert_eq!(level_for_zoom(f32::NAN), 0);
}

#[test]
fn level_zero_nearest_is_the_exact_warp() {
    let src = random_tiles();
    let sel = Mask::new();
    let m = scale_rotate_matrix((1.0, 1.0), 23.0, (17.0, -9.0), (300.0, 260.0));
    let exact = warp_pixels(&src, &sel, Warp::Affine(m), Mode::Nearest);
    let f = drag(
        &src,
        &sel,
        DragTarget::Warp(Warp::Affine(m)),
        0,
        Mode::Nearest,
    );
    assert_eq!(max_delta(&src, &exact, &f), 0);
}

#[test]
fn level_zero_bilinear_matches_when_not_shrinking() {
    let src = random_tiles();
    let sel = Mask::new();
    let m = scale_rotate_matrix((1.3, 1.1), -31.0, (5.5, 12.25), (280.0, 300.0));
    let exact = warp_pixels(&src, &sel, Warp::Affine(m), Mode::Bilinear);
    let f = drag(
        &src,
        &sel,
        DragTarget::Warp(Warp::Affine(m)),
        0,
        Mode::Bilinear,
    );
    let d = max_delta(&src, &exact, &f);
    // The exact kernel looks up weights tabulated every 1/4096 px. On this noisy
    // layer, that moves a channel by up to about 16 out of 32768. One 8-bit
    // display step is 128.
    assert!(d <= 24, "max delta {d}");
}

#[test]
fn selected_part_moves_over_what_stays() {
    let src = random_tiles();
    let sel = rect(40.0, 30.0, 420.0, 300.0);
    let m = scale_rotate_matrix((1.0, 1.0), 12.0, (60.0, 20.0), (200.0, 150.0));
    let exact = warp_pixels(&src, &sel, Warp::Affine(m), Mode::Nearest);
    let f = drag(
        &src,
        &sel,
        DragTarget::Warp(Warp::Affine(m)),
        0,
        Mode::Nearest,
    );
    assert_eq!(max_delta(&src, &exact, &f), 0);
}

#[test]
fn perspective_quad_level_zero_nearest_is_exact() {
    let src = random_tiles();
    let sel = Mask::new();
    let w = Warp::Quad {
        src: [-256.0, 0.0, 1024.0, 768.0],
        quad: [
            [-200.0, 30.0],
            [900.0, -20.0],
            [1000.0, 700.0],
            [-150.0, 760.0],
        ],
        perspective: 0.6,
    };
    let exact = warp_pixels(&src, &sel, w, Mode::Nearest);
    let f = drag(&src, &sel, DragTarget::Warp(w), 0, Mode::Nearest);
    assert_eq!(max_delta(&src, &exact, &f), 0);
}

#[test]
fn grid_warp_level_zero_nearest_is_exact() {
    let src = random_tiles();
    let sel = Mask::new();
    for blend in [false, true] {
        let mut g = GridWarp::new([0.0, 0.0, 512.0, 512.0], 2, 2, GridKind::Mesh);
        g.points[4] = [330.0, 200.0];
        g.points[0] = [-40.0, 30.0];
        g.blend = blend;
        let exact = gridwarp::warp_pixels(&src, &sel, &g, Mode::Nearest);
        let f = drag(&src, &sel, DragTarget::Grid(&g), 0, Mode::Nearest);
        assert_eq!(max_delta(&src, &exact, &f), 0, "blend {blend}");
    }
}

#[test]
fn coarse_levels_fill_whole_blocks() {
    let red: Px = [0.8, 0.1, 0.2, 1.0];
    let src = solid(100, 100, 600, 500, red);
    let sel = Mask::new();
    let m = scale_rotate_matrix((1.0, 1.0), 30.0, (0.0, 0.0), (350.0, 300.0));
    for level in 1..=MAX_LEVEL {
        let s = 1usize << level;
        for mode in [Mode::Nearest, Mode::Bilinear] {
            let f = drag(&src, &sel, DragTarget::Warp(Warp::Affine(m)), level, mode);
            // every source tile is redrawn (the layer moved off them)
            for k in src.keys() {
                assert!(f.touched.binary_search(k).is_ok(), "level {level}: {k:?}");
            }
            // the middle stays the solid color
            let mid = shown(&src, &f, tile_key(350, 300));
            let p = mid.get(350 % TILE, 300 % TILE);
            assert!(
                (0..4).all(|c| (p[c] - red[c]).abs() < 1e-3),
                "level {level}: {p:?}"
            );
            // blocks of s×s share one value
            for (k, t) in &f.tiles {
                let raw = t.raw();
                for by in (0..TILE).step_by(s) {
                    for bx in (0..TILE).step_by(s) {
                        let v = raw[by * TILE + bx];
                        for y in by..by + s {
                            for x in bx..bx + s {
                                assert_eq!(raw[y * TILE + x], v, "level {level} tile {k:?}");
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn nothing_is_drawn_outside_the_canvas() {
    let src = solid(0, 0, 900, 700, [0.0, 0.0, 0.0, 1.0]);
    let sel = Mask::new();
    let m = scale_rotate_matrix((2.0, 2.0), 0.0, (0.0, 0.0), (450.0, 350.0));
    let f = drag(
        &src,
        &sel,
        DragTarget::Warp(Warp::Affine(m)),
        1,
        Mode::Bilinear,
    );
    for &(x, y) in f.tiles.keys() {
        assert!(x >= 0 && y >= 0, "{x},{y}");
        assert!(x * TILE_I32 < CANVAS.0 as i32 && y * TILE_I32 < CANVAS.1 as i32);
    }
}

#[test]
fn coarse_grid_warp_draws_the_middle() {
    let blue: Px = [0.1, 0.2, 0.9, 1.0];
    let src = solid(0, 0, 512, 512, blue);
    let sel = Mask::new();
    let mut g = GridWarp::new([0.0, 0.0, 512.0, 512.0], 2, 2, GridKind::Lattice);
    g.points[4] = [300.0, 280.0];
    let f = drag(&src, &sel, DragTarget::Grid(&g), 2, Mode::Bilinear);
    let p = shown(&src, &f, (1, 1)).get(10, 10);
    assert!((0..4).all(|c| (p[c] - blue[c]).abs() < 1e-3), "{p:?}");
}

#[test]
fn far_apart_pixels_are_refused_before_any_buffer() {
    // two pixels 65535 px apart: a 64 GiB source rectangle
    let mut src = solid(0, 0, 1, 1, [1.0; 4]);
    src.extend(solid(65535, 65535, 65536, 65536, [1.0; 4]));
    let sel = Mask::new();
    let w = Warp::Affine(scale_rotate_matrix((1.0, 1.0), 5.0, (0.0, 0.0), (0.0, 0.0)));
    let bounds = source_bounds(&src, &sel, DragTarget::Warp(w)).unwrap();
    assert!(check_area(bounds, DragTarget::Warp(w)).is_err());
    // a normal layer passes
    let small = solid(10, 10, 300, 200, [1.0; 4]);
    let b = source_bounds(&small, &sel, DragTarget::Warp(w)).unwrap();
    assert!(check_area(b, DragTarget::Warp(w)).is_ok());
}

#[test]
fn a_grid_dragged_far_off_the_canvas_is_not_scanned() {
    // corners a million pixels out: the clipped table is tiny, the
    // triangles are huge (this took hours before the scan was clipped)
    let src = solid(0, 0, 200, 200, [1.0; 4]);
    let sel = Mask::new();
    let mut g = GridWarp::new([0.0, 0.0, 200.0, 200.0], 1, 1, GridKind::Mesh);
    g.points[3] = [1.0e6, 1.0e6];
    let start = std::time::Instant::now();
    let f = drag(&src, &sel, DragTarget::Grid(&g), 0, Mode::Nearest);
    assert!(!f.touched.is_empty());
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}
