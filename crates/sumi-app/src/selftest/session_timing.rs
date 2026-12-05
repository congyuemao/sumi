//! Opt-in (`SUMI_SESSION_TIMING=<.sai2 paths separated by ;>`): the same
//! editing session on real documents, once per rendering mode ("仅 CPU" and
//! "自动" by default; `SUMI_SESSION_MODES=cpu,auto,high,low` picks them,
//! `high` being the high-performance GPU, a discrete card where there is
//! one), timing every main-canvas frame. Prints one `SESSION_TIMING` line
//! per phase, with the GPU adapter once one composited. The documents are
//! only read.

use std::cell::RefCell;

use eframe::egui::{Modifiers, pos2, vec2};
use sumi_core::ToolKind;

use super::{MouseEvent, PenEvent, Step};
use crate::app::{App, CanvasTool};
use crate::ui::config::Rendering;

#[derive(Default)]
struct Session {
    paths: Vec<String>,
    modes: Vec<Rendering>,
    run: usize,
    /// Rotate steps so far in this run.
    turn: u32,
}

thread_local! {
    static SESSION: RefCell<Session> = RefCell::default();
}

fn current() -> (String, Rendering) {
    SESSION.with_borrow(|s| {
        let run = s.run.saturating_sub(1);
        let n = s.modes.len().max(1);
        let mode = s.modes.get(run % n).copied().unwrap_or(Rendering::Cpu);
        (s.paths[run / n].clone(), mode)
    })
}

/// Summarize the frames since the previous mark.
fn mark(app: &mut App, phase: &str) {
    let Some(log) = &mut app.frame_log else {
        return;
    };
    let frames = std::mem::take(&mut log.frames);
    let (path, mode) = current();
    let name = std::path::Path::new(&path)
        .file_name()
        .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
    let work: f64 = frames.iter().map(|f| f.0).sum();
    let work_max = frames.iter().map(|f| f.0).fold(0.0, f64::max);
    let interval: f64 = frames.iter().map(|f| f.1).sum();
    let interval_max = frames.iter().map(|f| f.1).fold(0.0, f64::max);
    let gpu = frames.iter().filter(|f| f.2).count();
    // Previews are throttled by wall time, so a slower side redraws more
    // often in the same drag: compare per redraw (frames that drew).
    let drew: Vec<f64> = frames.iter().map(|f| f.0).filter(|&w| w >= 2.0).collect();
    let per_redraw = drew.iter().sum::<f64>() / drew.len().max(1) as f64;
    println!(
        "SESSION_TIMING file={name} mode={mode:?} phase={phase} zoom={:.3} frames={} gpu_frames={gpu} work_ms={work:.1} work_max_ms={work_max:.1} redraws={} ms_per_redraw={per_redraw:.1} wall_ms={interval:.1} wall_max_ms={interval_max:.1}",
        app.view.zoom,
        frames.len(),
        drew.len()
    );
    if gpu > 0
        && let Some(adapter) = app.gpu_display.adapter_name()
    {
        println!("SESSION_GPU file={name} mode={mode:?} adapter={adapter}");
    }
    // every frame, as work ms with G for a GPU-shown frame
    if std::env::var_os("SUMI_SESSION_FRAMES").is_some() {
        let each: Vec<String> = frames
            .iter()
            .map(|f| format!("{:.0}{}", f.0, if f.2 { "G" } else { "" }))
            .collect();
        println!("SESSION_FRAMES phase={phase} {}", each.join(" "));
    }
}

fn waits(s: &mut Vec<Step>, n: usize) {
    s.extend((0..n).map(|_| Step::Wait));
}

/// 24 frames turning the transform's rotate handle, then letting go (the
/// last frames make the stationary preview).
fn rotate_steps(s: &mut Vec<Step>) {
    for _ in 0..24 {
        s.push(Step::Do(|app| {
            let step = SESSION.with_borrow_mut(|s| {
                s.turn += 1;
                s.turn
            });
            if let Some(t) = app.doc.transform.as_mut() {
                t.drag = Some((crate::xform::Handle::Rotate, pos2(0.0, 0.0)));
                t.set_angle(f64::from(step) * 0.015);
            }
        }));
    }
    s.push(Step::Do(|app| {
        if let Some(t) = app.doc.transform.as_mut() {
            t.drag = None;
        }
    }));
    waits(s, 3);
}

pub(super) fn session_timing(s: &mut Vec<Step>) {
    let Some(paths) = std::env::var_os("SUMI_SESSION_TIMING") else {
        return;
    };
    let paths: Vec<String> = paths
        .to_string_lossy()
        .split(';')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    let modes: Vec<Rendering> = std::env::var("SUMI_SESSION_MODES")
        .unwrap_or_else(|_| "cpu,auto".into())
        .split(',')
        .filter_map(|m| match m.trim() {
            "cpu" => Some(Rendering::Cpu),
            "auto" => Some(Rendering::Auto),
            "high" => Some(Rendering::HighPerformance),
            "low" => Some(Rendering::LowPower),
            _ => None,
        })
        .collect();
    let modes = if modes.is_empty() {
        vec![Rendering::Cpu, Rendering::Auto]
    } else {
        modes
    };
    let runs = paths.len() * modes.len();
    SESSION.with_borrow_mut(|s| {
        s.paths = paths;
        s.modes = modes;
    });
    for _ in 0..runs {
        session(s);
    }
    s.push(Step::Do(|app| {
        app.ui_cfg.rendering = Rendering::Cpu;
        app.frame_log = None;
        app.gpu_display.capture = true;
    }));
    s.push(Step::Wait);
}

fn session(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        SESSION.with_borrow_mut(|s| s.run += 1);
        let (path, mode) = current();
        app.ui_cfg.rendering = mode;
        app.gpu_display.pin_gpu = false;
        // reading GPU tiles back for the self-test's pixel checks waits for
        // the GPU: not what a frame costs
        app.gpu_display.capture = false;
        app.open_path(std::path::Path::new(&path));
        // the layer with the most tiles is the one moved below
        let doc = app.doc.editor.document();
        if let Some(layer) = doc
            .walk()
            .into_iter()
            .filter(|l| l.is_raster() && l.props.visible)
            .max_by_key(|l| l.tiles.len())
        {
            app.doc.active_layer = layer.id;
        }
        app.frame_log = Some(Default::default());
    }));
    waits(s, 6);
    s.push(Step::Do(|app| mark(app, "open")));
    for i in 0..24 {
        s.push(if i < 12 {
            Step::Do(|app| app.view.offset += vec2(-90.0, -50.0))
        } else {
            Step::Do(|app| app.view.offset += vec2(90.0, 50.0))
        });
    }
    waits(s, 2);
    s.push(Step::Do(|app| mark(app, "pan")));
    for i in 0..12 {
        s.push(if i < 6 {
            Step::Do(|app| {
                let area = app.canvas_area;
                app.view.zoom_at(area, area.center(), 1.25);
            })
        } else {
            Step::Do(|app| {
                let area = app.canvas_area;
                app.view.zoom_at(area, area.center(), 0.8);
            })
        });
    }
    waits(s, 2);
    s.push(Step::Do(|app| mark(app, "zoom")));
    for _ in 0..6 {
        s.push(Step::Do(|app| {
            let layer = app.doc.active_layer;
            let visible = app
                .doc
                .editor
                .document()
                .layer(layer)
                .is_ok_and(|l| l.props.visible);
            app.apply(sumi_core::Command::SetLayer {
                layer,
                name: None,
                opacity: None,
                visible: Some(!visible),
                blend: None,
                clipping: None,
                pass_through: None,
                locks: None,
                selection_source: None,
            });
        }));
        s.push(Step::Wait);
    }
    s.push(Step::Do(|app| mark(app, "toggle")));
    s.push(Step::Do(|app| {
        app.request_fit();
        app.set_canvas_tool(CanvasTool::Move);
    }));
    waits(s, 2);
    s.push(Step::Do(|app| mark(app, "fit")));
    let (a, b) = (pos2(300.0, 300.0), pos2(500.0, 420.0));
    s.push(Step::Mouse(vec![MouseEvent::DownMod(a, Modifiers::NONE)]));
    for i in 1..=24 {
        s.push(Step::Mouse(vec![MouseEvent::Move(
            a + (b - a) * (i as f32 / 24.0),
        )]));
    }
    s.push(Step::Mouse(vec![MouseEvent::Up(b)]));
    waits(s, 3);
    s.push(Step::Do(|app| {
        mark(app, "move");
        // the same layer turned by the transform's rotate handle
        SESSION.with_borrow_mut(|s| s.turn = 0);
        app.begin_transform(crate::xform::XformKind::Free);
    }));
    waits(s, 2);
    s.push(Step::Do(|app| mark(app, "rotate_start")));
    rotate_steps(s);
    s.push(Step::Do(|app| {
        mark(app, "rotate");
        app.finish_transform(false);
        // the same at half the zoom (the drag preview uses a coarser level)
        SESSION.with_borrow_mut(|s| s.turn = 0);
        let area = app.canvas_area;
        app.view.zoom_at(area, area.center(), 0.5);
        app.begin_transform(crate::xform::XformKind::Free);
    }));
    waits(s, 2);
    s.push(Step::Do(|app| mark(app, "rotate_half_start")));
    rotate_steps(s);
    s.push(Step::Do(|app| {
        mark(app, "rotate_half");
        app.finish_transform(false);
        let area = app.canvas_area;
        app.view.zoom_at(area, area.center(), 2.0);
        app.set_brush_tool(ToolKind::Pencil);
        app.brush_mut().size = 20.0;
    }));
    s.push(Step::Wait);
    s.push(Step::Do(|app| mark(app, "tool")));
    s.push(Step::Pen(vec![PenEvent::Down(pos2(320.0, 320.0), 0.7)]));
    for i in 1..=24 {
        let t = i as f32 / 24.0;
        s.push(Step::Pen(vec![PenEvent::Move(
            pos2(320.0 + 200.0 * t, 320.0 + 80.0 * (t * 6.0).sin()),
            0.8,
        )]));
    }
    s.push(Step::Pen(vec![PenEvent::Up(pos2(520.0, 320.0))]));
    waits(s, 3);
    s.push(Step::Do(|app| mark(app, "stroke")));
    for _ in 0..2 {
        s.push(Step::Do(|app| app.undo()));
        s.push(Step::Wait);
    }
    s.push(Step::Do(|app| {
        mark(app, "undo");
        use crate::gpu_display::Work;
        let doc = app.doc.editor.document();
        println!(
            "SESSION_TIMING canvas={}x{} layers={} auto_ms_per_tile(cpu,gpu) plain={:?} {:?} preview={:?} {:?}",
            doc.width,
            doc.height,
            doc.walk().len(),
            app.gpu_display.costs(Work::Plain),
            app.gpu_display.measured(Work::Plain),
            app.gpu_display.costs(Work::Preview),
            app.gpu_display.measured(Work::Preview),
        );
        app.frame_log = None;
        app.run_pending(crate::app::Pending::CloseDoc);
    }));
    waits(s, 2);
}
