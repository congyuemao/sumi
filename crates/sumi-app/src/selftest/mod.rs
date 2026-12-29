//! Scripted self-test: `SUMI_SELFTEST=<dir>` makes the app draw with a
//! simulated pen (pressure included), exercise undo/redo shortcuts, the
//! selection tools, move / transform, folders and masks, save `canvas.png`
//! (the document), `window.png` and `transform.png` (screenshots of the
//! app's own window, the second one mid-transform) into `<dir>`, print the
//! checks and quit — with exit code 1 if any check failed.
//!
//! The events go through egui exactly like real Windows Ink input does, so
//! this covers the whole input → live preview → committed stroke path,
//! including native floating canvas viewports with independent geometry.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui::{
    self, Event, Key, Modifiers, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase, pos2,
};
use sumi_core::texture::{self, Kind as AssetKind};
use sumi_core::{
    Color, Command, Document, Layer, LayerId, MaskInit, Outcome, Target, ToolKind, io,
};

use crate::app::{App, CanvasTool};

mod assets;
mod canvas_tools;
mod documents;
mod everyday;
mod file_viewer;
mod languages;
mod mcp;
mod migrate;
mod misc;
mod overflow;
mod panels;
mod pen;
mod rulers;
mod runner;
mod script;
mod selection_layers;
mod session_timing;
mod shapes;
mod text;
mod tools;

use assets::*;
use canvas_tools::*;
use documents::*;
use mcp::*;
use misc::*;
use panels::*;
use pen::*;
use rulers::*;
use script::{click, drag, drag_path, keys, pen_line, script};
use selection_layers::*;
use shapes::*;
use text::*;
use tools::*;

enum Step {
    CanvasDialogChoosePreset(&'static str),
    Wait,
    /// Wait until the window stopped resizing (maximizing arrives some time
    /// after the first frames, later on a busy machine).
    Settle,
    #[cfg_attr(
        not(windows),
        allow(dead_code, reason = "the AI connection is Windows-only")
    )]
    McpWait,
    #[cfg_attr(
        not(windows),
        allow(dead_code, reason = "the AI connection is Windows-only")
    )]
    McpLive,
    WaitAnts,
    WaitFilter,
    /// Until the transform preview caught up with the frame (20 s at most).
    WaitTransform,
    CancelFilterInFlight,
    WaitFilterWorker,
    /// Until the GPU display's pipelines are compiled (20 s at most).
    WaitGpu,
    MeasureFilterDrag(bool),
    /// One input batch, positions in canvas pixels.
    Pen(Vec<PenEvent>),
    WinTab(Vec<PenEvent>, bool),
    Mouse(Vec<MouseEvent>),
    PadPen(Vec<PenEvent>),
    PadMouse(Vec<MouseEvent>, PointerButton),
    ViewPen(Vec<PenEvent>),
    ViewMouse(Vec<MouseEvent>),
    ViewKeys(Vec<(Key, Modifiers)>),
    GridBox,
    GridGeometry(&'static str, Box<sumi_core::persgrid::PerspectiveGrid>),
    UiClick(&'static str),
    DialogButton(&'static str, usize),
    RevealToolOption(egui::Id),
    UiNamedId(&'static str, egui::Id),
    UiRightClick(&'static str),
    ColorToggle(usize),
    ToolCell(usize, usize),
    CustomShortcutRow,
    RecoveryFixtureRow,
    TextOptionClick(&'static str),
    /// Pick a row in an open combo using its screen geometry.
    UiChoice(&'static str, usize, usize),
    /// Open a texture picker, or click a named asset in its list.
    AssetPick(AssetKind, Option<&'static str>),
    UiDrag(&'static str, f32, Option<bool>),
    /// A vertical drag of the widget with this `Id::unique` name: the
    /// pointer goes to where the press was (its centre then) plus `dy`,
    /// pressing or releasing the primary button when given. With no button
    /// and `dy` 0 the pointer just moves onto the widget's centre: do that
    /// a frame before the press.
    UiDragV(&'static str, f32, Option<bool>),
    ShapeDrag(&'static str, f32, Option<bool>),
    OpenMenu(Key),
    Keys(Vec<(Key, Modifiers)>),
    Events(Vec<Event>),
    /// Keep these modifier keys held (from the next frame on).
    Hold(Modifiers),
    Do(fn(&mut App)),
    Context(fn(&mut App, &egui::Context)),
    FrameCheck(fn(&App, &egui::Context)),
    Screenshot(&'static str),
    FloatPencilClick,
    ToolPrefsClick,
    ToolPrefsSensitivity(bool),
    ToolPrefsScreenshot,
    Finish,
}

#[derive(Clone, Copy)]
enum PenEvent {
    Down(Pos2, f32),
    Move(Pos2, f32),
    Up(Pos2),
}

#[derive(Clone, Copy)]
enum MouseEvent {
    Down(Pos2),
    /// Button down with modifier keys (Shift / Alt / Ctrl + click).
    DownMod(Pos2, Modifiers),
    Move(Pos2),
    Up(Pos2),
    /// A right-button click.
    Right(Pos2),
}

pub struct SelfTest {
    dir: PathBuf,
    steps: Vec<Step>,
    next: usize,
    shot_done: Arc<AtomicBool>,
    waiting_for_shot: bool,
    held: Modifiers,
    ants_wait: Option<std::time::Instant>,
    filter_wait: Option<std::time::Instant>,
    gpu_wait: Option<std::time::Instant>,
    drag_timing: Option<(std::time::Instant, std::time::Duration)>,
    environment_checked: bool,
    frame_check: Option<fn(&App, &egui::Context)>,
    settle: Option<Settle>,
    /// The widget a click step is about to hit, its rectangle one frame ago
    /// and how often the step was put off because it moved.
    click_target: Option<(egui::Id, egui::Rect, u8)>,
    /// Where the last [`Step::UiDragV`] press went down.
    drag_anchor: Option<Pos2>,
    /// `SUMI_SELFTEST_DIGEST`: a hash of the document whenever it changed,
    /// per step, in `digest.tsv` (compare two runs to prove a refactor
    /// changed no pixels). The last key avoids rehashing unchanged state.
    digest: Option<(std::fs::File, (u64, u64))>,
}

struct Settle {
    start: std::time::Instant,
    rect: egui::Rect,
    stable: u32,
    frames: u32,
    resized_at: u32,
}

/// Layer pixels, masks, selection and layer list (not the composite: some
/// steps use canvases far too large to render whole).
fn digest(doc: &sumi_core::Document) -> String {
    let (mut a, mut b) = (0xcbf2_9ce4_8422_2325u64, 0x8422_2325_cbf2_9ce4u64);
    let mut eat = |bytes: &[u8]| {
        for &x in bytes {
            a = (a ^ u64::from(x)).wrapping_mul(0x0000_0100_0000_01b3);
            b = (b ^ u64::from(x.rotate_left(3))).wrapping_mul(0x0000_0100_0000_0193);
        }
    };
    let mask = |eat: &mut dyn FnMut(&[u8]), m: &sumi_core::selection::Mask| {
        let mut keys: Vec<_> = m.tiles.keys().copied().collect();
        keys.sort();
        for k in keys {
            eat(&k.0.to_le_bytes());
            eat(&k.1.to_le_bytes());
            for v in m.tiles[&k].iter() {
                eat(&v.to_bits().to_le_bytes());
            }
        }
    };
    eat(&[doc.width.to_le_bytes(), doc.height.to_le_bytes()].concat());
    eat(serde_json::to_string(&doc.layer_infos())
        .unwrap_or_default()
        .as_bytes());
    for layer in doc.walk() {
        let mut keys: Vec<_> = layer.tiles.keys().copied().collect();
        keys.sort();
        for k in keys {
            eat(&k.0.to_le_bytes());
            eat(&k.1.to_le_bytes());
            for px in layer.tiles[&k].raw() {
                for c in px {
                    eat(&c.to_le_bytes());
                }
            }
        }
        if let Some(m) = &layer.mask {
            mask(&mut eat, &m.hide);
        }
    }
    mask(&mut eat, doc.selection());
    format!("{a:016x}{b:016x}")
}

/// Failed checks (name and details).
static FAILURES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static PASSED: Mutex<usize> = Mutex::new(0);
/// Real input events dropped while the test ran (see [`SelfTest::hook`]).
static DROPPED: Mutex<usize> = Mutex::new(0);
/// Values kept between steps.
static STASH: Mutex<Option<HashMap<&'static str, f32>>> = Mutex::new(None);
#[derive(PartialEq)]
struct FilterBaseline {
    document: Vec<u8>,
    state: u64,
    steps: [usize; 2],
}

impl FilterBaseline {
    fn capture(app: &App) -> Self {
        Self {
            document: sumi_format::snapshot::encode(app.doc.editor.document()).unwrap(),
            state: app.doc.editor.state_id(),
            steps: [false, true].map(|redo| {
                app.doc.editor.history_commands(
                    redo,
                    sumi_core::command::HistoryScope::Step,
                    usize::MAX,
                )
            }),
        }
    }
}
static FILTER_BEFORE: Mutex<Option<FilterBaseline>> = Mutex::new(None);
static TABLET_PIXELS: Mutex<Option<Vec<u8>>> = Mutex::new(None);
type McpTestThread = std::thread::JoinHandle<Result<(), String>>;
static MCP_TEST: Mutex<Option<(std::time::Instant, McpTestThread)>> = Mutex::new(None);

/// eframe's app input hook only runs for the root window. Inject floating
/// input before egui processes that native viewport, including hit testing.
#[derive(Default)]
struct ViewInput {
    pencil_rect: Option<egui::Rect>,
    capture_prefs: bool,
    prefs_painted: bool,
    prefs_shapes: Vec<egui::epaint::ClippedShape>,
    pending: Option<(egui::ViewportId, Vec<Event>)>,
    /// Deterministic keyboard focus, even when the test desktop is inactive.
    focused: Option<egui::ViewportId>,
}

impl egui::Plugin for ViewInput {
    fn debug_name(&self) -> &'static str {
        "selftest floating input"
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        if ui.ctx().viewport_id() == egui::ViewportId::from_hash_of(("sumi-float", 3usize)) {
            self.pencil_rect = ui
                .ctx()
                .read_response(egui::Id::unique(("sumi-grid", 0usize, 0usize)))
                .map(|r| r.rect);
        }
        if !self.capture_prefs {
            return;
        }
        let ctx = ui.ctx();
        if ctx.viewport_id() == egui::ViewportId::from_hash_of(("sumi-float", 4usize)) {
            // eframe's immediate-viewport renderer does not service screenshot
            // callbacks. Composite its actual paint list at its desktop offset
            // into the root screenshot, which also shows the pressed button.
            let offset = ctx
                .input(|i| {
                    let root = i.raw.viewports.get(&egui::ViewportId::ROOT)?.inner_rect?;
                    Some(i.viewport().inner_rect?.min - root.min)
                })
                .unwrap_or_default();
            self.prefs_shapes = ctx.graphics(|g| g.clone().drain(&[], &Default::default()));
            for clipped in &mut self.prefs_shapes {
                clipped.clip_rect = clipped.clip_rect.translate(offset);
                clipped.shape.translate(offset);
            }
        } else if ctx.viewport_id() == egui::ViewportId::ROOT {
            self.prefs_painted |= !self.prefs_shapes.is_empty();
            let painter = ctx.debug_painter();
            for clipped in self.prefs_shapes.drain(..) {
                painter.with_clip_rect(clipped.clip_rect).add(clipped.shape);
            }
            // Keep drawing the overlay until the GPU returns the root screenshot.
        }
    }

    fn input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(focused) = self.focused {
            input.focused = input.viewport_id == focused;
            input
                .viewports
                .entry(input.viewport_id)
                .or_default()
                .focused = Some(input.focused);
        }
        if input.viewport_id == egui::ViewportId::ROOT {
            return;
        }
        input.events.clear();
        if self
            .pending
            .as_ref()
            .is_some_and(|(id, _)| *id == input.viewport_id)
        {
            input.events = self.pending.take().unwrap().1;
        }
    }
}

/// Record and print one check.
pub(crate) fn check(name: &str, ok: bool, detail: impl std::fmt::Display) {
    if ok {
        println!("selftest: CHECK ok   {name} ({detail})");
        *PASSED.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    } else {
        println!("selftest: CHECK FAIL {name} ({detail})");
        FAILURES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(format!("{name}: {detail}"));
    }
}

fn stash(key: &'static str, v: f32) {
    STASH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(key, v);
}

fn stashed(key: &str) -> f32 {
    STASH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(key).copied())
        .unwrap_or(f32::NAN)
}

fn layer_named<'a>(doc: &'a Document, name: &str) -> Option<&'a Layer> {
    doc.walk().into_iter().find(|l| l.props.name == name)
}

fn test_layer(app: &App) -> LayerId {
    layer_named(app.doc.editor.document(), "test").map_or(0, |l| l.id)
}

/// Alpha of the "test" layer at a pixel.
fn alpha(app: &App, x: i32, y: i32) -> f32 {
    layer_named(app.doc.editor.document(), "test").map_or(-1.0, |l| l.pixel(x, y)[3])
}

fn selected(app: &App, x: i32, y: i32) -> bool {
    app.doc.editor.document().selection().get(x, y) >= 0.5
}

/// The flattened picture's straight RGBA at a pixel.
fn render_px(app: &App, x: u32, y: u32) -> [u8; 4] {
    let doc = app.doc.editor.document();
    let rgba = doc.render_rgba8();
    let i = ((y * doc.width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

fn near(a: Option<(i32, i32, i32, i32)>, b: (i32, i32, i32, i32), tol: i32) -> bool {
    a.is_some_and(|a| {
        (a.0 - b.0).abs() <= tol
            && (a.1 - b.1).abs() <= tol
            && (a.2 - b.2).abs() <= tol
            && (a.3 - b.3).abs() <= tol
    })
}
