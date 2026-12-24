//! Optional main-canvas compositing. CPU documents and auxiliary views remain
//! authoritative; this cache contains only replaceable display pixels.
//! On the window's own device the compositor's tile textures are drawn as
//! they are (nothing is read back); on another device they are read back
//! and uploaded like CPU tiles.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::{egui, egui_wgpu::RenderState, wgpu};
use sumi_core::document::StrokeCache;
use sumi_core::{Document, StrokePreview, command::Dirty, tile::TileKey};
use sumi_gpu::{Compositor, DeepPipeline, Error, PlannedTile, PowerPreference};

use crate::canvas::{TILE_TEXTURE, TileTextures, View};
use crate::i18n::tr;
use crate::ui::config::Rendering;

mod choice;
pub(crate) use choice::{Backend, Work};

/// Source atlases resident at once, by what each visible tile's layers
/// take (a 1600x1400, 40-layer painting needs about 160 MB for the whole
/// canvas: its tiles hold 8 layers on average, 18 at most).
pub(crate) const SOURCE_BUDGET: u64 = 256 * 1024 * 1024;
const DISPLAY_TILES: usize = 256;
/// How often the navigator's CPU tiles catch up during a GPU-shown drag.
const AUX_INTERVAL: Duration = Duration::from_millis(500);
/// How often a frame looks again whether a pipeline compiled on a worker
/// thread is ready.
const STARTUP_POLL: Duration = Duration::from_millis(50);
/// Switching to the GPU uploads every visible tile's layers (about 120 MB
/// for a 16-layer painting, 140 ms in one frame on an RTX 4070 laptop).
/// Until they are resident the CPU tiles stay shown and at most this much
/// is uploaded per frame...
const WARM_UPLOAD: u64 = 16 * 1024 * 1024;
/// ...for at most this many frames (a preview changing its layer every
/// frame must not keep the GPU from ever showing).
const WARM_FRAMES: u32 = 12;
/// The GPU's own work is timed (waiting for it, which a frame otherwise
/// need not do) on the first few clean frames, then every this many.
const SAMPLE_EVERY: u32 = 8;
/// Timed GPU frames that keep their minimum before the average takes over.
const EXEC_EARLY: u32 = 3;

/// What this frame drew for "自动"; its cost is known a frame later.
#[derive(Clone, Copy, Debug)]
struct FrameSample {
    work: Work,
    backend: Backend,
    tiles: usize,
    /// Waited for the GPU to finish (a timed GPU frame).
    waited: Option<Duration>,
    /// False when the frame also did GPU work it did not show (uploading
    /// ahead of switching): its cost is no side's.
    valid: bool,
}

type Startup<T> = std::thread::JoinHandle<Result<T, Error>>;

fn join<T>(handle: Startup<T>) -> Result<T, Error> {
    handle
        .join()
        .unwrap_or_else(|_| Err(Error::Gpu("GPU startup panicked".into())))
}

fn spawn<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<Startup<T>, Error> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err(Error::Gpu("compositor panicked".into())))
        })
        .map_err(|e| Error::Gpu(e.to_string()))
}

/// What the canvas shows for a tile.
enum Shown {
    /// A compositor output registered with the window's renderer.
    Native(egui::TextureId),
    /// Read back from another device, or a CPU tile (a stroke).
    Managed(egui::TextureHandle),
}

impl Shown {
    fn id(&self) -> egui::TextureId {
        match self {
            Shown::Native(id) => *id,
            Shown::Managed(t) => t.id(),
        }
    }
}

pub(crate) struct GpuDisplay {
    shared: Option<RenderState>,
    // The window queue exists even when all layer compositing is on the CPU.
    pace_dx12: bool,
    window_fence: Option<wgpu::SubmissionIndex>,
    compositor: Option<Compositor>,
    /// Compiling the compositor's pipeline (about a second on a UHD 630)
    /// on a worker thread; the CPU tiles show meanwhile.
    startup: Option<Startup<Compositor>>,
    /// The same for the pipeline of deep folder stacks.
    deep_startup: Option<Startup<DeepPipeline>>,
    /// The compositor uses the window's device: its textures are drawn
    /// directly.
    direct: bool,
    mode: Rendering,
    failed: bool,
    pub(crate) no_adapter: bool,
    pub(crate) active: bool,
    /// "自动": CPU or GPU, whichever has been faster for this kind of work.
    choice: choice::Choice,
    /// This frame's draw, charged with the frame's cost in `end_frame`.
    frame: Option<FrameSample>,
    /// The GPU's own work per tile, from the timed frames.
    gpu_exec: Option<f64>,
    /// Timed GPU frames so far.
    exec_samples: u32,
    /// GPU frames since the last timed one.
    untimed: u32,
    /// Frames spent uploading ahead of switching to the GPU.
    warming: u32,
    /// "自动" always uses the GPU, and GPU startup is waited for rather
    /// than showing CPU tiles meanwhile (self-test and timing fixtures).
    pub(crate) pin_gpu: bool,
    aux_refreshed: Option<Instant>,
    /// The CPU tiles are up to date (just refreshed for other views, or
    /// nothing changed since): "自动" shows them rather than drawing the
    /// same tiles again.
    pub(crate) cpu_current: bool,
    /// Read shown pixels back (the self-test compares them with the CPU's;
    /// off while it times frames, as reading back waits for the GPU).
    pub(crate) capture: bool,
    /// While one layer is previewed: what lies below and above it, kept
    /// for the document as it is (set before each `prepare`; shared with
    /// the CPU tiles, so neither works it out twice).
    pub(crate) kept: Option<Arc<StrokeCache>>,
    shown: HashMap<TileKey, Shown>,
    /// Compositor outputs registered with the renderer (kept while their
    /// tile is visible, so a redraw reuses the registration).
    native: HashMap<TileKey, (egui::TextureId, wgpu::Texture)>,
    /// Shown pixels, captured only in the self-test process.
    pub(crate) pixels: HashMap<TileKey, Vec<u8>>,
    resident: VecDeque<TileKey>,
    reported: HashSet<&'static str>,
    note: Option<(&'static str, Instant)>,
    pub(crate) rendered: usize,
    pub(crate) uploaded: usize,
}

impl GpuDisplay {
    pub(crate) fn new(shared: Option<RenderState>) -> Self {
        let pace_dx12 = shared.as_ref().is_some_and(|state| {
            let info = state.adapter.get_info();
            info.backend == wgpu::Backend::Dx12 && info.device_type == wgpu::DeviceType::Cpu
        });
        Self {
            shared,
            pace_dx12,
            window_fence: None,
            compositor: None,
            startup: None,
            deep_startup: None,
            direct: false,
            mode: Rendering::Cpu,
            failed: false,
            no_adapter: false,
            active: false,
            choice: Default::default(),
            frame: None,
            gpu_exec: None,
            exec_samples: 0,
            untimed: 0,
            warming: 0,
            pin_gpu: false,
            aux_refreshed: None,
            cpu_current: false,
            capture: std::env::var_os("SUMI_SELFTEST").is_some(),
            kept: None,
            shown: HashMap::new(),
            native: HashMap::new(),
            pixels: HashMap::new(),
            resident: VecDeque::new(),
            reported: HashSet::new(),
            note: None,
            rendered: 0,
            uploaded: 0,
        }
    }

    pub(crate) fn reset_document(&mut self) {
        self.reset_view();
        if let Some(gpu) = &mut self.compositor {
            gpu.clear_cache();
        }
    }

    /// [`Self::reset_document`] for a newer state of the same document (an
    /// AI call's live preview): the uploaded layer tiles stay, because the
    /// compositor checks each one against the document before using it, so
    /// only the tiles that changed are uploaded again.
    pub(crate) fn reset_view(&mut self) {
        self.shown.clear();
        self.pixels.clear();
        self.free_native(|_| false);
        self.resident.clear();
        self.active = false;
    }

    pub(crate) fn invalidate(&mut self, dirty: &Dirty) {
        match dirty {
            Dirty::All => {
                self.shown.clear();
                self.pixels.clear();
            }
            Dirty::Tiles(keys) => {
                self.shown.retain(|k, _| !keys.contains(k));
                self.pixels.retain(|k, _| !keys.contains(k));
            }
            Dirty::Nothing => {}
        }
    }

    /// Unregister the outputs of tiles `keep` rejects.
    fn free_native(&mut self, keep: impl Fn(&TileKey) -> bool) {
        let Some(shared) = &self.shared else {
            self.native.clear();
            return;
        };
        let mut renderer = None;
        self.native.retain(|key, (id, _)| {
            keep(key) || {
                renderer
                    .get_or_insert_with(|| shared.renderer.write())
                    .free_texture(id);
                false
            }
        });
    }

    /// The textures to draw, per tile.
    pub(crate) fn shown(&self) -> impl Iterator<Item = (TileKey, egui::TextureId)> + '_ {
        self.shown.iter().map(|(k, s)| (*k, s.id()))
    }

    /// Show CPU tiles (a stroke in progress) for the tiles already shown.
    pub(crate) fn show_cpu_tiles(
        &mut self,
        cpu: &TileTextures,
        keys: impl IntoIterator<Item = TileKey>,
    ) {
        for key in keys {
            // Long strokes may extend outside the viewport. Keep the display
            // cache bounded even while borrowing CPU preview textures.
            if !self.shown.contains_key(&key) {
                continue;
            }
            if let Some(texture) = cpu.texture(&key) {
                self.shown.insert(key, Shown::Managed(texture.clone()));
            }
            if let Some(pixels) = cpu.pixels.get(&key) {
                self.pixels.insert(key, pixels.clone());
            }
        }
    }

    /// Whether the CPU tiles of the navigator and reference views catch up
    /// this frame. They always do unless the GPU may show this frame's
    /// `work` during a drag or preview (`busy`): then at most every
    /// AUX_INTERVAL.
    pub(crate) fn aux_refresh_due(&mut self, busy: bool, work: Work) -> bool {
        let gpu_may_show = self.mode != Rendering::Cpu
            && !self.failed
            && self.compositor.is_some()
            && (self.pin_gpu
                || self.mode != Rendering::Auto
                || self.choice.peek(work) == Backend::Gpu);
        let due = !gpu_may_show
            || !busy
            || self
                .aux_refreshed
                .is_none_or(|at| at.elapsed() >= AUX_INTERVAL);
        if due {
            self.aux_refreshed = Some(Instant::now());
        }
        due
    }

    /// The CPU redrew `tiles` of the main view, for "自动". While the GPU
    /// shows, the CPU only catches up for the navigator or reference views:
    /// that is part of the GPU frame's cost.
    pub(crate) fn record_cpu(&mut self, work: Work, tiles: usize) {
        if self.mode == Rendering::Auto && tiles != 0 && !self.active && self.frame.is_none() {
            self.frame = Some(FrameSample {
                work,
                backend: Backend::Cpu,
                tiles,
                waited: None,
                valid: true,
            });
        }
    }

    /// DX12 software presentation can accept new frames much faster than it
    /// retires their resources, especially in a remote or occluded window.
    /// eframe submits after our UI returns. Insert a marker behind that work
    /// on the next input pass and wait only for the older marker. This
    /// bounds the backlog while letting one frame overlap input handling.
    pub(crate) fn pace_window(&mut self) {
        let Some(state) = self.shared.as_ref().filter(|_| self.pace_dx12) else {
            return;
        };
        if let Some(previous) = &self.window_fence
            && state
                .device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(previous.clone()),
                    timeout: Some(Duration::from_secs(5)),
                })
                .is_err()
        {
            // Retain the marker for the next frame on a timeout.
            return;
        }
        self.window_fence = Some(state.queue.submit([]));
    }

    /// The previous frame's CPU time as eframe reports it (everything but
    /// waiting for the display): charge it to the side that drew that
    /// frame, for "自动". Call once per frame, before drawing.
    pub(crate) fn end_frame(&mut self, cpu_usage: Option<f32>) {
        let Some(f) = self.frame.take() else {
            return;
        };
        if self.mode != Rendering::Auto || !f.valid {
            return;
        }
        let Some(total) = cpu_usage.filter(|s| s.is_finite() && *s >= 0.0) else {
            self.choice.drew(f.work, f.backend, f.tiles);
            return;
        };
        let total = Duration::from_secs_f32(total);
        let cost = match (f.backend, f.waited) {
            (Backend::Cpu, _) => total,
            // the GPU works while the rest of a frame is done: the longer
            // of the two (the wait itself is not the frame's CPU work)
            (Backend::Gpu, Some(waited)) => total.saturating_sub(waited).max(waited),
            (Backend::Gpu, None) => total.max(Duration::from_secs_f64(
                self.gpu_exec.unwrap_or(0.0) * f.tiles as f64 / 1000.0,
            )),
        };
        self.choice.record(f.work, f.backend, cost, f.tiles);
    }

    /// Milliseconds per tile measured by "自动", CPU then GPU.
    pub(crate) fn costs(&self, work: Work) -> [f64; 2] {
        self.choice.costs(work)
    }

    /// Times measured so far by "自动", CPU then GPU.
    pub(crate) fn measured(&self, work: Work) -> [u32; 2] {
        self.choice.samples(work)
    }

    /// Wait for submitted GPU work (honest timings).
    pub(crate) fn finish(&self) {
        if let Some(gpu) = &self.compositor {
            let _ = gpu.finish();
        }
    }

    /// `expected`: a limit of the GPU display, not a failure. "自动" then
    /// quietly shows the CPU tiles; the other modes say so once.
    fn report(&mut self, reason: &'static str, expected: bool) {
        if expected && self.mode == Rendering::Auto {
            return;
        }
        if self.reported.insert(reason) {
            self.note = Some((reason, Instant::now()));
        }
    }

    pub(crate) fn status(&self) -> Option<&'static str> {
        self.note
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(8))
            .map(|(reason, _)| tr(reason))
    }

    pub(crate) fn configure(&mut self, mode: Rendering) {
        if mode == self.mode {
            return;
        }
        self.reset_document();
        self.compositor = None;
        // a build still running finishes on its own and is dropped
        self.startup = None;
        self.deep_startup = None;
        self.mode = mode;
        self.choice = Default::default();
        self.frame = None;
        self.gpu_exec = None;
        self.exec_samples = 0;
        self.untimed = 0;
        self.warming = 0;
        self.failed = false;
        self.no_adapter = false;
        self.reported.clear();
        self.note = None;
    }

    /// Start compiling the compositor on a worker thread.
    fn start(&mut self) {
        if self.mode == Rendering::Cpu
            || self.compositor.is_some()
            || self.startup.is_some()
            || self.failed
        {
            return;
        }
        let shared = self.shared.as_ref().filter(|s| {
            let wanted = match self.mode {
                Rendering::LowPower => wgpu::DeviceType::IntegratedGpu,
                Rendering::HighPerformance => wgpu::DeviceType::DiscreteGpu,
                _ => return true,
            };
            s.adapter.get_info().device_type == wanted
                || !s
                    .available_adapters
                    .iter()
                    .any(|a| a.get_info().device_type == wanted)
        });
        self.direct = shared.is_some();
        // On this thread: a start still running for an older mode must not
        // replace the error handler of this one.
        let device = shared
            .map(|s| Compositor::watch(s.device.clone(), s.queue.clone(), s.adapter.get_info()));
        let preference = match self.mode {
            Rendering::LowPower => PowerPreference::LowPower,
            Rendering::HighPerformance => PowerPreference::HighPerformance,
            _ => PowerPreference::None,
        };
        match spawn("sumi GPU startup", move || match device {
            Some(watched) => watched.build(),
            None => Compositor::new(preference),
        }) {
            Ok(handle) => self.startup = Some(handle),
            Err(e) => self.handle_error(e),
        }
    }

    /// Take what the worker threads finished (also on frames "自动" shows
    /// CPU tiles, so the GPU is ready once it is picked).
    fn collect(&mut self) {
        if self.startup.as_ref().is_some_and(|h| h.is_finished()) {
            match join(self.startup.take().expect("a startup")) {
                Ok(gpu) => self.compositor = Some(gpu),
                Err(e) => self.handle_error(e),
            }
        }
        if self.deep_startup.as_ref().is_some_and(|h| h.is_finished()) {
            let result = join(self.deep_startup.take().expect("a startup"));
            match (result, self.compositor.as_mut()) {
                (Ok(pipeline), Some(gpu)) => gpu.install_deep(pipeline),
                (Ok(_), None) => {}
                (Err(e), _) => self.handle_error(e),
            }
        }
    }

    /// Whether the compositor (and, for `deep` stacks, their pipeline) is
    /// ready. Waits for it only with `pin_gpu`.
    fn ready(&mut self, ctx: &egui::Context, deep: bool) -> Result<bool, Error> {
        if self.compositor.is_none() {
            self.start();
            let Some(handle) = self.startup.take() else {
                return Ok(false);
            };
            if !self.pin_gpu && !handle.is_finished() {
                self.startup = Some(handle);
                ctx.request_repaint_after(STARTUP_POLL);
                return Ok(false);
            }
            self.compositor = Some(join(handle)?);
        }
        let gpu = self.compositor.as_mut().expect("a compositor");
        if !deep || gpu.has_deep() {
            return Ok(true);
        }
        let handle = match self.deep_startup.take() {
            Some(handle) => handle,
            None => {
                let builder = gpu.deep_builder();
                spawn("sumi GPU deep startup", move || builder.build())?
            }
        };
        if !self.pin_gpu && !handle.is_finished() {
            self.deep_startup = Some(handle);
            ctx.request_repaint_after(STARTUP_POLL);
            return Ok(false);
        }
        gpu.install_deep(join(handle)?);
        Ok(true)
    }

    /// Whether the GPU display is still compiling a pipeline.
    pub(crate) fn starting(&self) -> bool {
        self.startup.is_some() || self.deep_startup.is_some()
    }

    /// Called after input, so a pan/zoom never displays a stale working set.
    /// `preview`: moved or transformed pixels or a gradient on one layer
    /// (the caller invalidates the tiles it changes). A filter preview
    /// (`filtering`) still shows through the CPU textures.
    pub(crate) fn prepare(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        area: egui::Rect,
        view: &View,
        preview: Option<&StrokePreview<'_>>,
        filtering: bool,
    ) {
        let was_active = std::mem::take(&mut self.active);
        if self.mode == Rendering::Cpu || self.failed {
            return;
        }
        // compiling starts at once, also while "自动" shows CPU tiles
        self.start();
        self.collect();
        if self.failed {
            return;
        }
        if filtering {
            self.shown.clear();
            self.pixels.clear();
            self.report("GPU 已回退到 CPU：滤镜预览", true); // i18n: key
            return;
        }
        let visible = visible_tiles(doc, area, view);
        if visible.len() > DISPLAY_TILES {
            self.reset_document();
            self.report("GPU 已回退到 CPU：可见图块超出显示缓存预算", true); // i18n: key
            return;
        }
        // a preview keeps what lies below and above its layer (filled only
        // for the tiles the GPU draws, in `render_visible`)
        if preview.is_none_or(|p| self.kept.as_ref().is_some_and(|c| c.layer() != p.layer)) {
            self.kept = None;
        }
        let work = Work::of(preview.is_some());
        let choosing = self.mode == Rendering::Auto && !self.pin_gpu;
        let cpu_current = std::mem::take(&mut self.cpu_current);
        if choosing && (cpu_current || self.choice.pick(work) == Backend::Cpu) {
            // the GPU tiles stay valid: invalidation still reaches them; a
            // later switch warms up afresh
            self.warming = 0;
            return;
        }
        let started = Instant::now();
        let before = self.rendered;
        let uploaded = self.uploaded;
        let warm = self.compositor.is_some();
        // Driver/API failures must never unwind through an editing gesture.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if !self.ready(ctx, false)? {
                return Ok(false);
            }
            let dirty: Vec<_> = visible
                .iter()
                .copied()
                .filter(|k| !self.shown.contains_key(k))
                .collect();
            let kept = self.kept.clone();
            let plans = match sumi_gpu::plan_tiles(doc, &dirty, preview, kept.as_deref()) {
                Ok(plans) => plans,
                Err(sumi_core::document::Unsupported::TooDeep) => {
                    self.reset_document();
                    self.report("GPU 已回退到 CPU：文件夹嵌套过深", true); // i18n: key
                    return Ok(false);
                }
            };
            if plans.iter().any(PlannedTile::needs_deep) && !self.ready(ctx, true)? {
                return Ok(false);
            }
            // switching from CPU tiles: upload over several frames (not in
            // the fixtures that pin the GPU: they time or check its frames)
            let mut n = plans.len();
            if !was_active && !self.pin_gpu && self.warming < WARM_FRAMES {
                let gpu = self.compositor.as_ref().expect("a compositor");
                let mut upload = 0;
                for (i, plan) in plans.iter().enumerate() {
                    upload += gpu.upload_bytes(plan);
                    if i > 0 && upload > WARM_UPLOAD {
                        n = i;
                        break;
                    }
                }
            }
            if n < plans.len() {
                self.warming += 1;
                self.render_visible(ctx, doc, &visible, &plans[..n], preview)?;
                ctx.request_repaint();
                return Ok(false);
            }
            self.warming = 0;
            self.render_visible(ctx, doc, &visible, &plans, preview)
                .map(|()| true)
        }))
        .unwrap_or_else(|_| Err(Error::Gpu("compositor panicked".into())));
        match result {
            Ok(shown) => self.active = shown,
            Err(e) => self.handle_error(e),
        }
        let tiles = self.rendered - before;
        if choosing && tiles != 0 && !self.active {
            // uploaded ahead of switching: this frame's cost is no side's
            self.frame = Some(FrameSample {
                work,
                backend: Backend::Gpu,
                tiles,
                waited: None,
                valid: false,
            });
        }
        // Uploading whole layers on a first visit is not what a redraw
        // costs. Uploading every frame (a source cache too small for the
        // document) is, so frames after the first are always counted.
        if choosing && tiles != 0 && self.active {
            if warm && (was_active || self.uploaded - uploaded <= tiles) {
                // Wait for the GPU to time its own work now and then (a
                // frame that is not timed does not wait: the GPU works while
                // the next frame is prepared), and only on a frame that
                // uploaded nothing, after a GPU frame: uploads (also those
                // still running from before a switch) are not a redraw.
                let clean = was_active && self.uploaded == uploaded;
                let timed =
                    clean && (self.exec_samples < EXEC_EARLY || self.untimed >= SAMPLE_EVERY);
                let waited = if timed {
                    let at = Instant::now();
                    let ok = self
                        .compositor
                        .as_ref()
                        .expect("active GPU")
                        .finish()
                        .is_ok();
                    ok.then(|| at.elapsed())
                } else {
                    None
                };
                if timed && waited.is_none() {
                    self.choice.drew(work, Backend::Gpu, tiles);
                } else {
                    if let Some(w) = waited {
                        let per = w.as_secs_f64() * 1000.0 / tiles as f64;
                        // the first few keep their minimum (a driver may
                        // still be compiling), as `choice` does
                        self.gpu_exec = Some(match self.gpu_exec {
                            None => per,
                            Some(e) if self.exec_samples < EXEC_EARLY => e.min(per),
                            Some(e) => e * 0.7 + per * 0.3,
                        });
                        self.exec_samples += 1;
                        self.untimed = 0;
                    } else {
                        self.untimed += 1;
                    }
                    self.frame = Some(FrameSample {
                        work,
                        backend: Backend::Gpu,
                        tiles,
                        waited,
                        valid: true,
                    });
                }
            } else {
                self.choice.drew(work, Backend::Gpu, tiles);
            }
        }
        if std::env::var_os("SUMI_GPU_TIMING").is_some() && tiles != 0 {
            println!(
                "display GPU tiles={tiles} uploaded={} elapsed_ms={:.3} per_tile_ms(cpu,gpu)={:?}",
                self.uploaded - uploaded,
                started.elapsed().as_secs_f64() * 1000.0,
                self.choice.costs(work)
            );
        }
    }

    fn handle_error(&mut self, error: Error) {
        eprintln!("GPU display falls back to the CPU: {error}");
        self.no_adapter = matches!(error, Error::NoAdapter(_));
        self.failed = !matches!(error, Error::Unsupported(_));
        self.reset_document();
        let expected = matches!(error, Error::Unsupported(_));
        self.report(
            match error {
                Error::NoAdapter(_) => "GPU 已回退到 CPU：没有可用的 GPU 适配器", // i18n: key
                Error::Unsupported(_) => "GPU 已回退到 CPU：图层超出 GPU 缓存或设备限制", // i18n: key
                Error::Gpu(_) => "GPU 已回退到 CPU：设备错误或设备已丢失（切换渲染设置可重试）", // i18n: key
            },
            expected,
        );
    }

    fn render_visible(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        visible: &[TileKey],
        plans: &[PlannedTile<'_>],
        preview: Option<&StrokePreview<'_>>,
    ) -> Result<(), Error> {
        self.shown.retain(|k, _| visible.contains(k));
        self.pixels.retain(|k, _| visible.contains(k));
        self.free_native(|k| visible.contains(k));
        let gpu = self.compositor.as_mut().expect("initialized compositor");
        gpu.health()?;
        self.resident.retain(|k| visible.contains(k));
        gpu.retain_tiles(self.resident.make_contiguous());
        let bytes = gpu.prepare_atlases(doc, preview, plans, SOURCE_BUDGET)?;
        self.resident.retain(|k| bytes.contains_key(k));
        let resident_bytes =
            |resident: &VecDeque<TileKey>| resident.iter().map(|k| bytes[k]).sum::<u64>();
        while resident_bytes(&self.resident) > SOURCE_BUDGET {
            self.resident.pop_front();
        }
        gpu.retain_tiles(self.resident.make_contiguous());
        let capture = self.capture;
        // Bound readback too; cold zoomed-out views cannot allocate a
        // document-sized transfer buffer or an unbounded set of source atlases.
        let most = if self.direct { usize::MAX } else { 4 };
        let mut rest = plans;
        while !rest.is_empty() {
            // as many tiles as fit the budget together
            let mut n = 0;
            let mut total = 0;
            while n < rest.len() && n < most && total + bytes[&rest[n].key()] <= SOURCE_BUDGET {
                total += bytes[&rest[n].key()];
                n += 1;
            }
            let (draw, later) = rest.split_at(n);
            let batch: Vec<_> = draw.iter().map(PlannedTile::key).collect();
            rest = later;
            for key in &batch {
                self.resident.retain(|k| k != key);
                self.resident.push_back(*key);
            }
            while resident_bytes(&self.resident) > SOURCE_BUDGET {
                self.resident.pop_front();
            }
            gpu.retain_tiles(self.resident.make_contiguous());
            gpu.render_planned(doc, draw)?;
            self.uploaded += gpu.stats().uploaded_tiles;
            if self.direct {
                let shared = self.shared.as_ref().expect("the window's device");
                for &key in &batch {
                    let (texture, view) = gpu.output(key).expect("a rendered tile");
                    let current = self.native.get(&key).filter(|(_, t)| t == texture);
                    let id = match current {
                        Some((id, _)) => *id,
                        None => {
                            let mut renderer = shared.renderer.write();
                            if let Some((old, _)) = self.native.remove(&key) {
                                renderer.free_texture(&old);
                            }
                            // as TILE_TEXTURE: crisp when zoomed in
                            let id = renderer.register_native_texture_with_sampler_options(
                                &shared.device,
                                view,
                                wgpu::SamplerDescriptor {
                                    mag_filter: wgpu::FilterMode::Nearest,
                                    min_filter: wgpu::FilterMode::Linear,
                                    ..Default::default()
                                },
                            );
                            self.native.insert(key, (id, texture.clone()));
                            id
                        }
                    };
                    self.shown.insert(key, Shown::Native(id));
                }
                if capture {
                    for (key, rgba) in batch.iter().zip(gpu.read_outputs(&batch)?) {
                        self.pixels.insert(*key, rgba);
                    }
                }
            } else {
                let pixels = gpu.read_outputs(&batch)?;
                for (key, rgba) in batch.iter().zip(pixels) {
                    let (w, h) = doc.tile_extent(*key);
                    let image = egui::ColorImage::from_rgba_premultiplied([w, h], &rgba);
                    let name = format!("gpu tile {},{}", key.0, key.1);
                    let texture = ctx.load_texture(name, image, TILE_TEXTURE);
                    self.shown.insert(*key, Shown::Managed(texture));
                    if capture {
                        self.pixels.insert(*key, rgba);
                    }
                }
            }
            self.rendered += batch.len();
        }
        Ok(())
    }

    pub(crate) fn stats(&self) -> Option<sumi_gpu::Stats> {
        self.compositor.as_ref().map(Compositor::stats)
    }

    /// The graphics adapter compositing, once started (for timing reports).
    pub(crate) fn adapter_name(&self) -> Option<String> {
        self.compositor
            .as_ref()
            .map(|c| c.adapter_info().name.clone())
    }
}

/// Conservative inverse bounds include rotated and mirrored views. Visit far
/// tiles first so the bounded source cache ends with the nearest visible tiles.
pub(crate) fn visible_tiles(doc: &Document, area: egui::Rect, view: &View) -> Vec<TileKey> {
    if !area.is_positive() {
        return Vec::new();
    }
    let bounds = egui::Rect::from_points(
        &[
            area.left_top(),
            area.right_top(),
            area.right_bottom(),
            area.left_bottom(),
        ]
        .map(|p| view.to_canvas(area, p)),
    );
    let (nx, ny) = doc.tile_grid();
    let x0 = ((bounds.min.x / 256.0).floor() as i32).clamp(0, nx);
    let y0 = ((bounds.min.y / 256.0).floor() as i32).clamp(0, ny);
    let x1 = ((bounds.max.x / 256.0).ceil() as i32).clamp(0, nx);
    let y1 = ((bounds.max.y / 256.0).ceil() as i32).clamp(0, ny);
    let mut keys: Vec<_> = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .take(DISPLAY_TILES + 1)
        .collect();
    let center = view.to_canvas(area, area.center());
    let distance = |(x, y): TileKey| {
        (egui::pos2(x as f32 * 256.0 + 128.0, y as f32 * 256.0 + 128.0) - center).length_sq()
    };
    keys.sort_by(|a, b| distance(*b).total_cmp(&distance(*a)));
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_handles_rotation_mirroring_and_off_canvas() {
        let doc = Document::new(4000, 3000, None).unwrap();
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        let mut view = View::default();
        view.center_on(area, egui::pos2(2000.0, 1500.0));
        for mirror in [false, true] {
            view.mirror = mirror;
            view.set_angle(area, 0.7);
            view.center_on(area, egui::pos2(2000.0, 1500.0));
            let keys = visible_tiles(&doc, area, &view);
            for y in (0..300).step_by(10) {
                for x in (0..400).step_by(10) {
                    let p = view.to_canvas(area, egui::pos2(x as f32, y as f32));
                    assert!(
                        keys.contains(&(
                            (p.x / 256.0).floor() as i32,
                            (p.y / 256.0).floor() as i32
                        ))
                    );
                }
            }
        }
        view.center_on(area, egui::pos2(-5000.0, -5000.0));
        assert!(visible_tiles(&doc, area, &view).is_empty());
    }

    #[test]
    fn startup_compiles_on_a_worker_thread() {
        let _turn = sumi_gpu::device_test_lock();
        let ctx = egui::Context::default();
        let doc = Document::new(300, 16, None).unwrap();
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 16.0));
        let mut display = GpuDisplay::new(None);
        display.configure(Rendering::LowPower);
        let started = Instant::now();
        display.prepare(&ctx, &doc, area, &View::default(), None, false);
        // the frame shows CPU tiles instead of waiting for the device and
        // the pipeline (hundreds of milliseconds at least)
        assert!(!display.active);
        assert!(display.starting() || display.failed);
        assert!(started.elapsed() < Duration::from_millis(100));
        let deadline = Instant::now() + Duration::from_secs(30);
        while display.starting() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            display.prepare(&ctx, &doc, area, &View::default(), None, false);
        }
        if display.no_adapter {
            eprintln!("SKIP display startup: no adapter");
            return;
        }
        display.prepare(&ctx, &doc, area, &View::default(), None, false);
        assert!(display.active);
        assert_eq!(display.rendered, 2);
    }

    #[test]
    fn switching_to_the_gpu_uploads_over_several_frames() {
        let _turn = sumi_gpu::device_test_lock();
        let ctx = egui::Context::default();
        // 4 tiles of 40 layers: 20 MB of sources each
        let mut doc = Document::new(512, 512, None).unwrap();
        let paint = sumi_core::tile::Tile::filled([0.5; 4]);
        doc.layers = (1..=40)
            .map(|id| {
                let mut l = sumi_core::Layer::new(id, "paint");
                for key in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    l.tiles.insert(key, paint.clone());
                }
                l
            })
            .collect();
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(512.0, 512.0));
        let mut display = GpuDisplay::new(None);
        display.configure(Rendering::LowPower);
        let mut frames = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !display.active && Instant::now() < deadline && frames.len() < 2000 {
            let before = display.rendered;
            display.prepare(&ctx, &doc, area, &View::default(), None, false);
            if display.no_adapter || display.failed {
                eprintln!("SKIP warm-up: no adapter");
                return;
            }
            if display.rendered != before {
                frames.push((display.rendered - before, display.active));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // one tile's sources per frame while the CPU tiles show, then the
        // last tile and the switch
        assert_eq!(frames, [(1, false), (1, false), (1, false), (1, true)]);
    }

    #[test]
    fn cached_preview_fits_even_when_plain_source_estimate_exceeds_budget() {
        let _turn = sumi_gpu::device_test_lock();
        let mut doc = Document::new(1, 1, None).unwrap();
        let paint = sumi_core::tile::Tile::filled([1.0; 4]);
        doc.layers = (1..=511)
            .map(|id| {
                let mut l = sumi_core::Layer::new(id, "paint");
                l.tiles.insert((0, 0), paint.clone());
                l
            })
            .collect();
        let preview = StrokePreview {
            layer: 511,
            tiles: &Default::default(),
            mask: &Default::default(),
        };
        let mut display = GpuDisplay::new(None);
        display.configure(Rendering::LowPower);
        display.pin_gpu = true;
        display.kept = doc.stroke_cache(preview.layer).map(Arc::new);
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0));
        display.prepare(
            &egui::Context::default(),
            &doc,
            area,
            &View::default(),
            Some(&preview),
            false,
        );
        if display.no_adapter {
            eprintln!("SKIP display atlas budget: no adapter");
            return;
        }
        assert!(display.active);
        assert_eq!(display.rendered, 1);
        assert_eq!(display.stats().unwrap().texture_bytes, 2 * 256 * 256 * 8);
    }

    #[test]
    fn device_failure_falls_back_without_repeated_notice_or_retry() {
        let _turn = sumi_gpu::device_test_lock();
        let ctx = egui::Context::default();
        let doc = Document::new(16, 16, None).unwrap();
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(16.0, 16.0));
        let mut display = GpuDisplay::new(None);
        display.configure(Rendering::LowPower);
        // wait for startup instead of showing CPU tiles meanwhile
        display.pin_gpu = true;
        display.prepare(&ctx, &doc, area, &View::default(), None, false);
        if display.no_adapter {
            eprintln!("SKIP display device failure: no adapter");
            return;
        }
        assert!(display.active);
        // Exercise the same returned-error path as prepare; the crate also
        // destroys a real device in its regression test.
        display.handle_error(Error::Gpu("injected device loss".into()));
        let first = display.note;
        display.prepare(&ctx, &doc, area, &View::default(), None, false);
        display.handle_error(Error::Gpu("injected device loss".into()));
        assert!(!display.active);
        assert_eq!(display.note, first);
        assert!(display.shown.is_empty());
        display.configure(Rendering::Auto);
        assert!(!display.failed);
    }
}
