//! Opt-in window-path timing, run only inside the isolated self-test. Edits and
//! fixture construction are outside the redraw interval; transfer/readback and
//! egui texture enqueue are inside it. Vsync/presentation is not measured.

use std::time::Instant;

use eframe::egui;
use sumi_core::command::Dirty;
use sumi_core::tile::Tile;
use sumi_core::{
    BlendMode, Color, Command, Document, Editor, Layer, StrokePoint, Target, ToolKind,
};

use crate::{
    canvas::{TileTextures, View},
    gpu_display::{GpuDisplay, visible_tiles},
    selftest::check,
    ui::config::Rendering,
};

fn scene(layers: usize) -> Document {
    let mut doc = Document::new(4000, 3000, None).unwrap();
    doc.layers.clear();
    for i in 0..layers {
        let mut layer = Layer::new(i as u32 + 1, "display timing");
        layer.props.blend = [
            BlendMode::Normal,
            BlendMode::Multiply,
            BlendMode::Screen,
            BlendMode::Overlay,
            BlendMode::LinearDodge,
        ][i % 5];
        layer.props.opacity = 0.35 + (i % 7) as f32 * 0.09;
        for y in 0..12 {
            for x in 0..16 {
                let a = 0.25 + ((i as i32 + x + y) % 5) as f32 * 0.13;
                let mut tile = Tile::filled([
                    (0.15 + (i % 3) as f32 * 0.2) * a,
                    (0.25 + (x % 3) as f32 * 0.2) * a,
                    (0.35 + (y % 3) as f32 * 0.2) * a,
                    a,
                ]);
                for pixel in tile.raw_mut().iter_mut().step_by(257) {
                    *pixel = [0; 4];
                }
                layer.tiles.insert((x, y), tile);
            }
        }
        doc.layers.push(layer);
    }
    doc
}

pub(crate) fn run(ctx: &egui::Context, gpu: &mut GpuDisplay) {
    gpu.configure(Rendering::Auto);
    gpu.pin_gpu = true;
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
    let mut view = View::default();
    view.center_on(area, egui::pos2(2000.0, 1500.0));
    for n in [10, 50] {
        gpu.reset_document();
        let mut editor = Editor::new(scene(n));
        let mut cpu = TileTextures::default();
        let visible = visible_tiles(editor.document(), area, &view);
        let start = Instant::now();
        cpu.refresh(ctx, editor.document(), visible.clone(), None);
        let cpu_cold = start.elapsed().as_secs_f64() * 1000.0;
        let start = Instant::now();
        gpu.prepare(ctx, editor.document(), area, &view, None, false);
        gpu.finish();
        let gpu_cold = start.elapsed().as_secs_f64() * 1000.0;
        if gpu.no_adapter {
            println!("selftest: SKIP display timing: no compatible adapter");
            break;
        }
        check("timing fixture uses GPU", gpu.active, n);
        let mut cpu_ms = Vec::new();
        let mut gpu_ms = Vec::new();
        let mut aux_ms = Vec::new();
        for sample in 0..9 {
            let mut brush = ToolKind::Pencil.preset();
            brush.size = 12.0;
            brush.color = Color([190, 35, 120]);
            editor
                .apply(Command::Stroke {
                    layer: (n / 2 + 1) as u32,
                    brush,
                    points: vec![
                        StrokePoint {
                            x: 1990.0,
                            y: 1490.0,
                            pressure: 0.8,
                            tip_angle: None,
                        },
                        StrokePoint {
                            x: 2010.0,
                            y: 1505.0,
                            pressure: 0.9,
                            tip_angle: None,
                        },
                    ],
                    target: Target::Pixels,
                    symmetry: None,
                })
                .unwrap();
            // The first editor's All flag precedes the first stroke.
            let _ = editor.take_dirty();
            let keys = vec![(7, 5)];
            gpu.invalidate(&Dirty::Tiles(keys.iter().copied().collect()));
            let start = Instant::now();
            cpu.refresh(ctx, editor.document(), keys.clone(), None);
            let ct = start.elapsed().as_secs_f64() * 1000.0;
            let start = Instant::now();
            gpu.prepare(ctx, editor.document(), area, &view, None, false);
            gpu.finish();
            let gt = start.elapsed().as_secs_f64() * 1000.0;
            if sample > 0 {
                cpu_ms.push(ct);
                gpu_ms.push(gt);
                aux_ms.push(ct + gt);
            }
            let actual = &gpu.pixels[&(7, 5)];
            let expected = &cpu.pixels[&(7, 5)];
            check(
                "timing displayed tile matches CPU",
                actual
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(*b) <= 1),
                n,
            );
            check(
                "timing source cache bounded",
                gpu.stats()
                    .is_some_and(|s| s.texture_bytes <= crate::gpu_display::SOURCE_BUDGET),
                n,
            );
            editor.undo().unwrap();
            gpu.invalidate(&editor.take_dirty());
            gpu.prepare(ctx, editor.document(), area, &view, None, false);
        }
        println!(
            "DISPLAY_BENCH layers={n} canvas=4000x3000 view=1000x700 zoom=1 visible={} cold_cpu_ms={cpu_cold:.3} cold_gpu_ms={gpu_cold:.3} cpu_ms={cpu_ms:?} gpu_ms={gpu_ms:?} gpu_with_cpu_aux_ms={aux_ms:?}",
            visible.len()
        );
        // Pan far away and back: off-screen source/output tiles must disappear
        // and revisiting them must reconstruct exactly the CPU pixels.
        let old = visible;
        view.center_on(area, egui::pos2(3500.0, 2500.0));
        gpu.prepare(ctx, editor.document(), area, &view, None, false);
        check(
            "pan evicts off-screen display tiles",
            old.iter().all(|k| !gpu.pixels.contains_key(k)),
            n,
        );
        view.center_on(area, egui::pos2(2000.0, 1500.0));
        gpu.prepare(ctx, editor.document(), area, &view, None, false);
        let keys = visible_tiles(editor.document(), area, &view);
        let expected = editor.document().render_tiles_premul8(&keys, None, None);
        check(
            "pan back restores displayed pixels",
            keys.iter()
                .zip(expected)
                .all(|(k, p)| gpu.pixels[k].iter().zip(p).all(|(a, b)| a.abs_diff(b) <= 1)),
            n,
        );
    }
    gpu.configure(Rendering::Cpu);
    gpu.pin_gpu = false;
}
