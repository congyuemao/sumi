//! Opt-in (`SUMI_STARTUP_TIMING=<output file>`): how long start-up takes.
//! Records the time from `main` to each marked step and to the end of the
//! first frames, writes one `label<TAB>ms` line per mark to the file and
//! exits after the third frame (or after the idle check).

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static MARKS: Mutex<Vec<(String, f64)>> = Mutex::new(Vec::new());
static FRAMES: Mutex<u32> = Mutex::new(0);
static WRITTEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn enabled() -> Option<&'static std::ffi::OsString> {
    static PATH: OnceLock<Option<std::ffi::OsString>> = OnceLock::new();
    PATH.get_or_init(|| std::env::var_os("SUMI_STARTUP_TIMING"))
        .as_ref()
}

/// Call first thing in `main`.
pub fn start() {
    START.get_or_init(Instant::now);
}

/// Records how long it took to reach `label`.
pub fn mark(label: &str) {
    if enabled().is_none() {
        return;
    }
    let ms = START
        .get()
        .map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0);
    if let Ok(mut marks) = MARKS.lock() {
        marks.push((label.to_owned(), ms));
    }
}

/// Call at the end of every frame.
pub fn frame_done(ctx: &eframe::egui::Context) {
    let Some(path) = enabled() else {
        return;
    };
    let frame = {
        let Ok(mut frames) = FRAMES.lock() else {
            return;
        };
        *frames += 1;
        *frames
    };
    if frame <= 3 {
        mark(&format!("frame {frame}"));
    }
    if frame < 3 {
        ctx.request_repaint();
        return;
    }
    // `SUMI_STARTUP_IDLE=<seconds>`: then stay idle that long and count the
    // frames the window draws on its own (an idle window should draw none).
    let idle = std::env::var("SUMI_STARTUP_IDLE")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let since = START.get().map_or(0.0, |s| s.elapsed().as_secs_f64());
    let first_done = MARKS
        .lock()
        .ok()
        .and_then(|m| {
            m.iter()
                .find(|(l, _)| l == "frame 3")
                .map(|(_, ms)| ms / 1000.0)
        })
        .unwrap_or(since);
    if frame > 3 && idle > 0.0 {
        // what made this idle frame happen (egui records the call sites)
        let causes: Vec<String> = ctx.repaint_causes().iter().map(|c| c.to_string()).collect();
        mark(&format!(
            "idle frame {} caused by {}",
            frame - 3,
            causes.join(", ")
        ));
    }
    if since - first_done < idle {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(
            idle - (since - first_done),
        ));
        return;
    }
    if WRITTEN.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if idle > 0.0 {
        mark(&format!("idle frames {}", frame - 3));
    }
    let text: String = MARKS
        .lock()
        .map(|m| {
            m.iter()
                .map(|(l, ms)| {
                    format!(
                        "{l}	{ms:.1}
"
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let _ = std::fs::write(path, text);
    // A diagnostic run: leave at once, without the normal close (which a
    // dialog such as the recovery prompt would hold up) or its saves.
    std::process::exit(0);
}
