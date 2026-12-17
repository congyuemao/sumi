//! Dense flat fixtures shared by CPU and GPU. Both sizes run even in --quick:
//! the GPU comparison is a fixed experiment, not a scaled stroke workload.
use super::Bench;
use std::{cell::RefCell, hint::black_box, time::Instant};
use sumi_core::tile::{TILE, Tile};
use sumi_core::{BlendMode, Document, Layer};
use sumi_gpu::{Compositor, Error, PowerPreference};

fn scene(w: u32, h: u32, n: usize) -> Document {
    let mut d = Document::new(w, h, None).unwrap();
    d.layers.clear();
    let keys: Vec<_> = (0..h.div_ceil(TILE as u32))
        .flat_map(|y| (0..w.div_ceil(TILE as u32)).map(move |x| (x as i32, y as i32)))
        .collect();
    for i in 0..n {
        let mut l = Layer::new(i as u32 + 1, "GPU benchmark");
        l.props.blend = [
            BlendMode::Normal,
            BlendMode::Multiply,
            BlendMode::Screen,
            BlendMode::Overlay,
            BlendMode::LinearDodge,
        ][i % 5];
        l.props.opacity = 0.35 + (i % 7) as f32 * 0.09;
        for &(x, y) in &keys {
            let a = 0.25 + ((i as i32 + x + y) % 5) as f32 * 0.13;
            let mut t = Tile::filled([
                (0.15 + (i % 3) as f32 * 0.2) * a,
                (0.25 + (x % 3) as f32 * 0.2) * a,
                (0.35 + (y % 3) as f32 * 0.2) * a,
                a,
            ]);
            // Transparent holes; allocations are independent, not shared solid
            // tiles. This makes CPU/GPU source-memory accounting meaningful.
            for p in t.raw_mut().iter_mut().step_by(257) {
                *p = [0; 4];
            }
            l.tiles.insert((x, y), t);
        }
        d.layers.push(l);
    }
    d
}

pub(super) fn run(b: &mut Bench) {
    let names = [
        "composite.gpu.first",
        "composite.gpu.changed_full",
        "composite.gpu.changed_tile",
        "composite.gpu.cpu_first",
        "composite.gpu.cpu_changed_full",
        "composite.gpu.cpu_changed_tile",
        "composite.gpu.tree_frame",
        "composite.gpu.preview_view",
        "composite.gpu.preview_view_direct",
    ];
    if !names.iter().any(|name| b.wants(name)) {
        return;
    }
    let preference = match std::env::var("SUMI_GPU_POWER").as_deref() {
        Ok("high") => PowerPreference::HighPerformance,
        Ok("low") | Err(_) => PowerPreference::LowPower,
        Ok(x) => panic!("unknown SUMI_GPU_POWER {x:?}; use low or high"),
    };
    let start = Instant::now();
    let mut gpu = match Compositor::new(preference) {
        Ok(gpu) => gpu,
        Err(Error::NoAdapter(e)) => {
            eprintln!("SKIP composite.gpu: {e}");
            return;
        }
        Err(e) => panic!("GPU initialization: {e}"),
    };
    eprintln!(
        "GPU adapter: {:?}; preference {preference:?}; device/pipeline startup {:.3} ms",
        gpu.adapter_info(),
        start.elapsed().as_secs_f64() * 1000.0
    );
    if b.wants(names[6]) {
        tree_frame(b, &mut gpu);
    }
    if b.wants(names[7]) || b.wants(names[8]) {
        preview_view(b, &mut gpu);
    }
    for (w, h) in [(800, 600), (4000, 3000)] {
        if !names[..6].iter().any(|name| b.wants(name)) {
            break;
        }
        for n in [1, 10, 50] {
            // 4000x3000 x 50 dense layers holds about 5 GiB on each side
            // (integrated GPUs take theirs from system memory too): on a
            // 16 GB machine the process peaked at 11.8 GB and other programs
            // crashed (2026-11-21). Only on request.
            if (w, n) == (4000, 50) && std::env::var_os("SUMI_BENCH_BIG").is_none() {
                eprintln!("SKIP {w}x{h} {n} flat GPU layers: set SUMI_BENCH_BIG=1");
                continue;
            }
            gpu.clear_cache();
            let d = scene(w, h, n);
            let mut changed = d.clone();
            changed.layers[n / 2]
                .tiles
                .get_mut(&(0, 0))
                .unwrap()
                .set(0, 0, [0.2, 0.1, 0.3, 0.5]);
            let params = format!("{w}x{h}, {n} flat layers, 5-mode cycle");
            let pixels = f64::from(w) * f64::from(h);
            // CPU timing precedes GPU population: a resident 4.7 GiB GPU copy
            // would unfairly penalize the CPU through shared-memory pressure.
            b.run(
                names[3],
                params.clone(),
                pixels,
                "pixels/s",
                || (),
                |_| {
                    black_box(d.render_rgba8());
                },
            );
            b.run(
                names[4],
                params.clone(),
                pixels,
                "pixels/s",
                || (),
                |_| {
                    black_box(changed.render_rgba8());
                },
            );
            b.run(
                names[5],
                params.clone(),
                (TILE * TILE) as f64,
                "pixels/s",
                || (),
                |_| {
                    black_box(changed.render_tiles_rgba8(&[(0, 0)], None));
                },
            );
            // Validate the actual large fixture too, outside all timed samples.
            {
                let actual = gpu.render_rgba8(&d).unwrap();
                let reference = d.render_rgba8();
                assert_eq!(actual.len(), reference.len());
                let delta = actual
                    .iter()
                    .zip(&reference)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0);
                assert!(delta <= 1, "{params}: GPU/CPU channel difference {delta}");
                assert_eq!(
                    gpu.stats().uploaded_tiles,
                    d.layers.iter().map(|l| l.tiles.len()).sum::<usize>()
                );
                eprintln!("GPU correctness {params}: max channel difference {delta}/255");
            }
            let gpu = RefCell::new(&mut gpu);
            b.run(
                names[0],
                params.clone(),
                pixels,
                "pixels/s",
                || gpu.borrow_mut().clear_cache(),
                |_| {
                    black_box(gpu.borrow_mut().render_rgba8(&d).unwrap());
                },
            );
            b.run(
                names[1],
                params.clone(),
                pixels,
                "pixels/s",
                || {
                    black_box(gpu.borrow_mut().render_rgba8(&d).unwrap());
                },
                |_| {
                    let mut g = gpu.borrow_mut();
                    black_box(g.render_rgba8(&changed).unwrap());
                    assert_eq!(g.stats().uploaded_tiles, 1);
                },
            );
            let stats = gpu.borrow().stats();
            let cpu_bytes = d
                .layers
                .iter()
                .map(|l| l.tiles.len() as u64 * (TILE * TILE * 8) as u64)
                .sum::<u64>();
            eprintln!(
                "GPU memory {w}x{h} {n} layers: CPU source {cpu_bytes} B; textures {} B; outputs {} B; staging {} B; metadata {} B; retained CPU snapshot references {} B; cumulative process peak {} B",
                stats.texture_bytes,
                stats.output_bytes,
                stats.readback_buffer_bytes,
                stats.metadata_bytes,
                stats.retained_cpu_tile_bytes,
                super::peak(),
            );
            b.run(
                names[2],
                params,
                (TILE * TILE) as f64,
                "pixels/s",
                || {
                    black_box(gpu.borrow_mut().render_tiles_rgba8(&d, &[(0, 0)]).unwrap());
                },
                |_| {
                    let mut g = gpu.borrow_mut();
                    black_box(g.render_tiles_rgba8(&changed, &[(0, 0)]).unwrap());
                    assert_eq!(g.stats().uploaded_tiles, 1);
                },
            );
        }
    }
}

/// The CPU's `composite.stroke_frame` on the GPU: a stroke drawn on a layer
/// in the middle of a 50-layer tree (folders, pass-through, clipping, a
/// mask, Normal/Multiply/Screen), one refresh of 4 tiles including the
/// readback. The preview tiles are new each time (as while drawing), so
/// they are uploaded every frame.
fn tree_frame(b: &mut Bench, gpu: &mut Compositor) {
    use std::collections::HashMap;
    use sumi_core::document::StrokePreview;
    use sumi_core::{BrushParams, LayerId, StrokeBuilder, StrokePoint};
    let (w, h, n) = (4000, 3000, 50);
    let e = super::scene(w, h, n, true);
    let d = e.document();
    let rasters: Vec<LayerId> = d
        .walk()
        .into_iter()
        .filter(|l| l.is_raster())
        .map(|l| l.id)
        .collect();
    let layer = rasters[rasters.len() / 2];
    let mut builder = StrokeBuilder::for_document(BrushParams::default(), d).unwrap();
    let l = d.layer(layer).unwrap();
    for i in 0..20 {
        builder
            .push(
                l,
                StrokePoint {
                    x: 40.0 + i as f32 * 20.0,
                    y: 40.0 + i as f32 * 15.0,
                    pressure: 1.0,
                    tip_angle: None,
                },
            )
            .unwrap();
    }
    let preview = builder.preview(layer);
    let keys = [(0, 0), (1, 0), (0, 1), (1, 1)];
    gpu.clear_cache();
    {
        let shown = gpu
            .render_tiles_premul8_with(d, &keys, Some(&preview), None)
            .unwrap();
        let reference = d.render_tiles_premul8(&keys, Some(&preview), None);
        let delta = shown
            .iter()
            .flatten()
            .zip(reference.iter().flatten())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        eprintln!("GPU tree frame: max channel difference {delta}/255");
    }
    let gpu = RefCell::new(gpu);
    b.run(
        "composite.gpu.tree_frame",
        format!("{w}x{h}, {n} raster layers, 4 tiles"),
        4.0 * 65536.,
        "pixels/s",
        || {
            // new pixel buffers: uploaded like a stroke's
            preview
                .tiles
                .iter()
                .map(|(k, t)| {
                    let mut t = t.clone();
                    t.raw_mut()[0][3] ^= 1;
                    (*k, t)
                })
                .collect::<HashMap<_, _>>()
        },
        |tiles| {
            let p = StrokePreview {
                layer,
                tiles,
                mask: preview.mask,
            };
            black_box(
                gpu.borrow_mut()
                    .render_tiles_premul8_with(d, &keys, Some(&p), None)
                    .unwrap(),
            );
        },
    );
}

/// A preview over a whole layer (moving all its pixels, a gradient) on the
/// 50-layer tree: the GPU display redraws only the visible tiles, here 8 × 6
/// (a 2048 × 1536 view at 100 %), with new preview pixels each time. The CPU
/// redraws every tile the layer touches (`composite.preview_frame.cached`).
fn preview_view(b: &mut Bench, gpu: &mut Compositor) {
    use std::collections::HashMap;
    use sumi_core::LayerId;
    use sumi_core::document::StrokePreview;
    let (w, h, n) = (4000, 3000, 50);
    let e = super::scene(w, h, n, true);
    let d = e.document();
    let rasters: Vec<LayerId> = d
        .walk()
        .into_iter()
        .filter(|l| l.is_raster())
        .map(|l| l.id)
        .collect();
    let layer = rasters[rasters.len() / 2];
    let keys: Vec<_> = (2..8).flat_map(|y| (4..12).map(move |x| (x, y))).collect();
    let source = &d.layer(layer).unwrap().tiles;
    let mask = HashMap::new();
    gpu.clear_cache();
    let gpu = RefCell::new(gpu);
    b.run(
        "composite.gpu.preview_view",
        format!("{w}x{h}, {n} raster layers, {} visible tiles", keys.len()),
        (keys.len() * TILE * TILE) as f64,
        "pixels/s",
        || {
            // the whole layer changed: new pixel buffers everywhere
            source
                .iter()
                .map(|(k, t)| {
                    let mut t = t.clone();
                    t.raw_mut()[0][3] ^= 1;
                    (*k, t)
                })
                .collect::<HashMap<_, _>>()
        },
        |tiles| {
            let p = StrokePreview {
                layer,
                tiles,
                mask: &mask,
            };
            black_box(
                gpu.borrow_mut()
                    .render_tiles_premul8_with(d, &keys, Some(&p), None)
                    .unwrap(),
            );
        },
    );
    // as the window draws it: into the tile textures, nothing read back
    // (waiting for the GPU to finish, so the time is the GPU's)
    b.run(
        "composite.gpu.preview_view_direct",
        format!("{w}x{h}, {n} raster layers, {} visible tiles", keys.len()),
        (keys.len() * TILE * TILE) as f64,
        "pixels/s",
        || {
            source
                .iter()
                .map(|(k, t)| {
                    let mut t = t.clone();
                    t.raw_mut()[0][3] ^= 1;
                    (*k, t)
                })
                .collect::<HashMap<_, _>>()
        },
        |tiles| {
            let p = StrokePreview {
                layer,
                tiles,
                mask: &mask,
            };
            let mut g = gpu.borrow_mut();
            g.render_tiles_to_textures(d, &keys, Some(&p), None)
                .unwrap();
            g.finish().unwrap();
        },
    );
}
