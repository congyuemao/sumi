use super::*;

fn reference_wand_scanlines(
    pixels: &Tiles,
    (width, height): (u32, u32),
    (x, y): (i32, i32),
    tolerance: u8,
    antialias: bool,
    exclude: Option<&WandExclusion<'_>>,
) -> Mask {
    let mut out = Mask::new();
    let (w, h) = (width as i32, height as i32);
    if x < 0 || y < 0 || x >= w || y >= h {
        return out;
    }
    let seed = to_rgba8(pixel(pixels, x, y));
    let near =
        |c: [u8; 4]| (0..4).all(|i| (c[i] as i32 - seed[i] as i32).abs() <= tolerance as i32);
    // Dense buffers and the scanline fill cover only the box of the layer's
    // tiles plus one pixel: beyond it everything is empty and connected, so
    // that part is either filled entirely (by whole tiles) or not at all. A
    // huge canvas with a small drawing then needs no canvas-sized buffer.
    let full = |v: f32| v != 0.0;
    let tile_box = search_bounds(pixels, exclude, w, h);
    let (rx0, ry0, rx1, ry1) = match tile_box {
        Some((a, c, d, e)) => (
            (a - 1).max(0),
            (c - 1).max(0),
            (d + 1).min(w),
            (e + 1).min(h),
        ),
        None => (0, 0, 0, 0),
    };
    let inside = |px: i32, py: i32| px >= rx0 && py >= ry0 && px < rx1 && py < ry1;
    // a point of the box that lies outside the tiles (the margin) is part of
    // the empty space outside
    let outer = |px: i32, py: i32| {
        tile_box.is_none_or(|(a, c, d, e)| px < a || py < c || px >= d || py >= e)
    };
    let (wu, hu) = ((rx1 - rx0).max(0) as usize, (ry1 - ry0).max(0) as usize);
    let blocked = |i: usize| {
        exclude.is_some_and(|e| (e.contains)(rx0 + (i % wu) as i32, ry0 + (i / wu) as i32))
    };
    let ok: Vec<bool> = read_pixels(pixels, rx0, ry0, wu, hu)
        .into_iter()
        .enumerate()
        .map(|(i, p)| near(to_rgba8(p)) && !blocked(i))
        .collect();
    let mut fill = vec![0.0f32; wu * hu];
    let mut stack = Vec::new();
    let empty_near = near(to_rgba8(TRANSPARENT));
    let mut outside_filled = false;
    if inside(x, y) {
        stack.push(((x - rx0) as usize, (y - ry0) as usize));
    } else {
        // seed in the empty space outside: all of it is filled, plus whatever
        // connects to it through the box margin
        outside_filled = true;
    }
    if outside_filled {
        for yy in 0..hu {
            for xx in 0..wu {
                let (gx, gy) = (rx0 + xx as i32, ry0 + yy as i32);
                if outer(gx, gy) && (xx == 0 || yy == 0 || xx + 1 == wu || yy + 1 == hu) {
                    stack.push((xx, yy));
                }
            }
        }
    }
    while let Some((sx, sy)) = stack.pop() {
        let row = sy * wu;
        if full(fill[row + sx]) || !ok[row + sx] {
            continue;
        }
        let (mut l, mut r) = (sx, sx);
        while l > 0 && !full(fill[row + l - 1]) && ok[row + l - 1] {
            l -= 1;
        }
        while r + 1 < wu && !full(fill[row + r + 1]) && ok[row + r + 1] {
            r += 1;
        }
        fill[row + l..=row + r].fill(1.0);
        if !outside_filled
            && empty_near
            && (l..=r).any(|xx| outer(rx0 + xx as i32, ry0 + sy as i32))
        {
            // reached the empty space outside the box: all of it is filled
            outside_filled = true;
        }
        for ny in [sy.wrapping_sub(1), sy + 1] {
            if ny >= hu {
                continue;
            }
            let nrow = ny * wu;
            let mut xx = l;
            while xx <= r {
                if !full(fill[nrow + xx]) && ok[nrow + xx] {
                    stack.push((xx, ny));
                    while xx <= r && ok[nrow + xx] {
                        xx += 1;
                    }
                } else {
                    xx += 1;
                }
            }
        }
    }
    // The outside is filled but inside the box the fill has not reached it
    // yet (the seed was outside): fill from the box edge.
    if outside_filled {
        let mut again = Vec::new();
        for yy in 0..hu {
            for xx in 0..wu {
                if outer(rx0 + xx as i32, ry0 + yy as i32)
                    && ok[yy * wu + xx]
                    && !full(fill[yy * wu + xx])
                {
                    again.push((xx, yy));
                }
            }
        }
        while let Some((sx, sy)) = again.pop() {
            let i = sy * wu + sx;
            if full(fill[i]) || !ok[i] {
                continue;
            }
            fill[i] = 1.0;
            if sx > 0 {
                again.push((sx - 1, sy));
            }
            if sx + 1 < wu {
                again.push((sx + 1, sy));
            }
            if sy > 0 {
                again.push((sx, sy - 1));
            }
            if sy + 1 < hu {
                again.push((sx, sy + 1));
            }
        }
    }
    if antialias {
        let hard = fill;
        fill = (0..hard.len())
            .map(|i| {
                if blocked(i) {
                    0.0
                } else {
                    corner_coverage(i, wu, hu, |p| hard[p] > 0.0)
                }
            })
            .collect();
    }
    out.write_rect(rx0, ry0, wu, hu, &fill);
    if outside_filled {
        fill_outside(&mut out, w, h, (rx0, ry0, rx1, ry1));
    }
    out.prune();
    out
}

fn reference_morph(
    mut buf: Vec<f32>,
    bw: usize,
    bh: usize,
    n: u32,
    grow: bool,
    outside: f32,
) -> Vec<f32> {
    if bw == 0 || bh == 0 {
        return buf;
    }
    let pick = |a: f32, b: f32| if grow { a.max(b) } else { a.min(b) };
    let at = |buf: &[f32], x: isize, y: isize| -> f32 {
        if x < 0 || y < 0 || x >= bw as isize || y >= bh as isize {
            outside
        } else {
            buf[y as usize * bw + x as usize]
        }
    };
    let config = crate::parallelism::snapshot();
    let rows = bh.div_ceil(config.workers().min(16)).max(1);
    // one pass: each result row by `f(x, y)`
    let pass = |f: &(dyn Fn(isize, isize) -> f32 + Sync)| -> Vec<f32> {
        let mut out = vec![0.0; bw * bh];
        // Small maps on this thread, as in `morph`. The comparison makes ten
        // thousand passes; with threads for each, a busy machine needed a
        // quarter of an hour for them.
        if out.len() < 65536 {
            for (i, o) in out.iter_mut().enumerate() {
                *o = f((i % bw) as isize, (i / bw) as isize);
            }
            return out;
        }
        config.scope(|scope| {
            for (k, chunk) in out.chunks_mut(rows * bw).enumerate() {
                scope.spawn(move || {
                    for (i, o) in chunk.iter_mut().enumerate() {
                        let idx = k * rows * bw + i;
                        *o = f((idx % bw) as isize, (idx / bw) as isize);
                    }
                });
            }
        });
        out
    };
    for step in 0..n {
        buf = if step % 2 == 0 {
            // square: along the row, then along the column
            let row =
                pass(&|x, y| pick(pick(at(&buf, x - 1, y), at(&buf, x, y)), at(&buf, x + 1, y)));
            pass(&|x, y| pick(pick(at(&row, x, y - 1), at(&row, x, y)), at(&row, x, y + 1)))
        } else {
            pass(&|x, y| {
                [(-1, 0), (1, 0), (0, -1), (0, 1)]
                    .iter()
                    .fold(at(&buf, x, y), |v, &(dx, dy)| {
                        pick(v, at(&buf, x + dx, y + dy))
                    })
            })
        };
    }
    buf
}

impl Mask {
    fn reference_grow_by(&mut self, n: u32, grow: bool) {
        let Some((x0, y0, x1, y1)) = self.bounds() else {
            return;
        };
        let pad = if grow { n as i32 } else { 0 };
        let (ox, oy) = (x0 - pad, y0 - pad);
        let (bw, bh) = ((x1 - x0 + 2 * pad) as usize, (y1 - y0 + 2 * pad) as usize);
        let buf = self.read_rect(ox, oy, bw, bh);
        let buf = reference_morph(buf, bw, bh, n, grow, 0.0);
        let mut out = Mask::new();
        out.write_rect(ox, oy, bw, bh, &buf);
        *self = out;
        self.prune();
    }
}

pub(crate) struct Rng(u32);

impl Rng {
    pub(crate) fn new(seed: u32) -> Self {
        Self(seed)
    }

    pub(crate) fn next(&mut self, limit: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        ((u64::from(self.0) * u64::from(limit)) >> 32) as u32
    }

    pub(crate) fn pixel(&mut self) -> Px {
        let a = [0, 1, self.next(32769), 32768][self.next(4) as usize] as f32 / ONE;
        [a * self.next(32769) as f32 / ONE, a * 0.5, a, a]
    }
}

pub(crate) fn assert_mask_bits(actual: &Mask, expected: &Mask) {
    assert_eq!(actual.tiles.len(), expected.tiles.len());
    for (key, t) in &expected.tiles {
        assert_eq!(actual.tiles[key].len(), t.len(), "tile {key:?}");
        assert!(
            actual.tiles[key]
                .iter()
                .zip(t.iter())
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "tile {key:?}"
        );
    }
}

impl Mask {
    fn reference_outline(&self) -> Vec<[(i32, i32); 2]> {
        let inside = |x: i32, y: i32| self.get(x, y) >= 0.5;
        let Some((x0, y0, x1, y1)) = self.bounds() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // horizontal borders: between rows y − 1 and y
        for y in y0..=y1 {
            let mut run: Option<i32> = None;
            for x in x0..=x1 {
                let edge = x < x1 && inside(x, y - 1) != inside(x, y);
                match (edge, run) {
                    (true, None) => run = Some(x),
                    (false, Some(s)) => {
                        out.push([(s, y), (x, y)]);
                        run = None;
                    }
                    _ => {}
                }
            }
        }
        // vertical: between columns x − 1 and x
        for x in x0..=x1 {
            let mut run: Option<i32> = None;
            for y in y0..=y1 {
                let edge = y < y1 && inside(x - 1, y) != inside(x, y);
                match (edge, run) {
                    (true, None) => run = Some(y),
                    (false, Some(s)) => {
                        out.push([(x, s), (x, y)]);
                        run = None;
                    }
                    _ => {}
                }
            }
        }
        out
    }
}

#[test]
fn outline_matches_pixel_scan_in_order_across_tiles() {
    let mut rng = Rng::new(0x9347aa1);
    let mut m = rect(-280., -7., 520., 258.);
    let check = |m: &Mask| assert_eq!(m.outline(), m.reference_outline());
    let mut seam = rect(243., 253., 256., 256.);
    seam.tile_mut((1, 0));
    seam.tile_mut((0, 1));
    check(&seam);
    check(&m);
    m.tiles.remove(&(0, 0));
    m.tiles.remove(&(1, 1));
    check(&m);
    let mut m = Mask::new();
    for (x, y) in [(-273, -263), (-18, -7), (241, 250), (508, -1)] {
        for j in y..y + 32 {
            for i in x..x + 32 {
                m.set(i, j, [0.0, 0.499, 0.5, 0.75, 1.0][rng.next(5) as usize]);
            }
        }
    }
    check(&m);
}

#[test]
fn perf_grow_shrink_matches_original() {
    let mut rng = Rng::new(0xc8fed91);
    for case in 0..260 {
        let (w, h) = (1 + rng.next(137) as usize, 1 + rng.next(19) as usize);
        let (ox, oy) = (-4, 250);
        let mut input = Mask::new();
        let pixels: Vec<_> = (0..w * h)
            .map(|i| match case % 5 {
                0 => 1.0,
                1 => f32::from((i % w).abs_diff(w / 2) + (i / w).abs_diff(h / 2) < h / 2),
                2 => f32::from(rng.next(5) == 0),
                3 => {
                    if rng.next(6) == 0 {
                        0.0
                    } else {
                        0.375
                    }
                }
                _ => rng.next(32769) as f32 / ONE,
            })
            .collect();
        input.write_rect(ox, oy, w, h, &pixels);
        let steps = case % 26;
        let grow = case / 26 % 2 == 0;
        let mut expected = input.clone();
        expected.reference_grow_by(steps, grow);
        input.grow_by(steps, grow);
        assert_mask_bits(&input, &expected);
        let outside = if case % 3 == 0 {
            0.5
        } else {
            f32::from(case % 3 == 1)
        };
        let expected = reference_morph(pixels.clone(), w, h, steps, grow, outside);
        let got = morph(pixels, w, h, steps, grow, outside);
        assert!(
            got.iter()
                .zip(expected)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
    }
}

#[test]
fn wand_runs_and_fronts_match_pixel_search() {
    let mut rng = Rng::new(0xc012388);
    for (w, h) in [(1, 1), (1, 17), (23, 1), (20, 25), (259, 11)] {
        for case in 0..50 {
            let n = w * h;
            let open: Vec<_> = (0..n).map(|_| rng.next(10) < case % 11).collect();
            let seed = rng.next(n as u32) as usize;
            let mut expected = vec![false; n];
            let mut stack = vec![seed];
            while let Some(i) = stack.pop() {
                if !open[i] || expected[i] {
                    continue;
                }
                expected[i] = true;
                if i % w > 0 {
                    stack.push(i - 1);
                }
                if i % w + 1 < w {
                    stack.push(i + 1);
                }
                if i >= w {
                    stack.push(i - w);
                }
                if i + w < n {
                    stack.push(i + w);
                }
            }
            assert_eq!(wand_component(w, seed, &open), expected);
            let pass: Vec<_> = (0..n).map(|_| rng.next(4) != 0).collect();
            let steps = case % 6;
            let mut got = expected.clone();
            grow_wand(&mut got, w, steps, |i| pass[i]);
            for _ in 0..steps {
                let prev = expected.clone();
                for (i, &set) in prev.iter().enumerate() {
                    if !set {
                        continue;
                    }
                    let (x, y) = (i % w, i / w);
                    for row in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                        for col in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                            expected[row * w + col] |= pass[row * w + col];
                        }
                    }
                }
            }
            assert_eq!(got, expected);
        }
    }
}

#[test]
fn perf_wand_commands_match_original() {
    use crate::{Command, Document, Editor, Layer, SampleSource};
    let mut rng = Rng::new(0xb75f5b);
    for case in 0..320 {
        let (w, h) = match case {
            0 => (1, 1),
            1 => (crate::document::MAX_SIDE, 1),
            _ => (
                if case % 17 == 0 {
                    263
                } else {
                    1 + rng.next(29)
                },
                1 + rng.next(16),
            ),
        };
        let mut doc = Document::new(w, h, None).unwrap();
        let second = doc.alloc_id();
        doc.layers.push(Layer::new(second, "sample"));
        doc.layers[1].props.selection_source = true;
        for layer in &mut doc.layers {
            let color = rng.pixel();
            for y in 0..h {
                for x in 0..w.min(270) {
                    let p = if case % 5 == 0 || rng.next(5) != 0 {
                        color
                    } else {
                        rng.pixel()
                    };
                    layer
                        .tiles
                        .entry(tile_key(x as i32, y as i32))
                        .or_insert_with(Tile::transparent)
                        .set(x as usize % TILE, y as usize % TILE, p);
                }
            }
        }
        let mut prior = rect(1.5, -1.0, f64::from(w.min(12)), f64::from(h) / 2.0);
        doc.restore_selection(std::sync::Arc::new(prior.clone()));
        let (source, tiles) = match case % 4 {
            0 => (
                SampleSource::Layer(doc.layers[0].id),
                doc.layers[0].tiles.clone(),
            ),
            1 => (SampleSource::Layer(second), doc.layers[1].tiles.clone()),
            2 => (SampleSource::Flattened, doc.flattened_tiles()),
            _ => (SampleSource::Marked, doc.marked_tiles()),
        };
        let (x, y) = match case % 7 {
            0 => (-1, 0),
            1 => (w as i32 - 1, h as i32 - 1),
            2 => (0, 0),
            _ => (rng.next(w) as i32, rng.next(h) as i32),
        };
        let tolerance = case as u8;
        let combine = [
            Combine::Replace,
            Combine::Add,
            Combine::Subtract,
            Combine::Intersect,
        ][case / 4 % 4];
        let antialias = case / 16 % 2 == 0;
        let ignore_selected = case / 32 % 2 == 0;
        let blocked = |x, y| ignore_selected && prior.get(x, y) > 0.0;
        let barrier = prior
            .bounds()
            .filter(|_| ignore_selected)
            .map(|bounds| WandExclusion {
                bounds,
                contains: &blocked,
            });
        let mode = if case / 64 % 2 == 0 {
            FillMode::Connected
        } else {
            FillMode::AllSimilar
        };
        let area = if mode == FillMode::Connected {
            reference_wand_scanlines(
                &tiles,
                (w, h),
                (x, y),
                tolerance,
                antialias,
                barrier.as_ref(),
            )
        } else if x < 0 || blocked(x, y) {
            Mask::new()
        } else {
            let seed = to_rgba8(pixel(&tiles, x, y));
            let inside = |i: usize| {
                let (px, py) = ((i % w as usize) as i32, (i / w as usize) as i32);
                !blocked(px, py)
                    && to_rgba8(pixel(&tiles, px, py))
                        .iter()
                        .zip(seed)
                        .all(|(&c, s)| c.abs_diff(s) <= tolerance)
            };
            let mut m = Mask::new();
            for i in 0..w as usize * h as usize {
                let (px, py) = ((i % w as usize) as i32, (i / w as usize) as i32);
                let v = if antialias && !blocked(px, py) {
                    corner_coverage(i, w as usize, h as usize, inside)
                } else {
                    f32::from(inside(i))
                };
                if v > 0.0 {
                    m.set(px, py, v);
                }
            }
            m
        };
        prior.combine(&area, combine);
        crate::canvas_ops::crop_mask(&mut prior, w, h);
        let mut editor = Editor::new(doc);
        editor
            .apply(Command::SelectWand {
                x: f64::from(x),
                y: f64::from(y),
                source,
                mode,
                tolerance,
                gap: 0,
                expand: 0,
                omissions: false,
                antialias,
                ignore_selected,
                combine,
            })
            .unwrap();
        assert_mask_bits(editor.document().selection(), &prior);
    }
}

#[test]
fn perf_morph_word_edges_match_original() {
    let mut rng = Rng::new(0x58fc2e);
    for w in [
        1,
        63,
        64,
        65,
        127,
        128,
        129,
        crate::document::MAX_SIDE as usize,
    ] {
        let row: Vec<_> = (0..w * 3).map(|_| f32::from(rng.next(2) == 1)).collect();
        for n in [1, 2, 25] {
            for grow in [false, true] {
                for outside in [0.0, 1.0] {
                    let expected = reference_morph(row.clone(), w, 3, n, grow, outside);
                    let actual = morph(row.clone(), w, 3, n, grow, outside);
                    assert!(
                        actual
                            .iter()
                            .zip(&expected)
                            .all(|(a, b)| a.to_bits() == b.to_bits())
                    );
                }
            }
        }
    }
}
