//! Layer-tree compositor, usable headless or with the window's wgpu device.
//!
//! Callers keep the CPU document as the authority and fall back on [`Error`].
//! Each tile runs the program `Document::tile_program` makes (folders,
//! pass-through folders, clipping, masks, every blend mode, the stroke
//! preview). A raster layer's effects (water fringe, binary color, paper)
//! are worked out on the CPU and uploaded as that layer's tile, again only
//! when its tiles or settings change. A folder's paper is applied in the
//! shader (the texture's values are a source; the arithmetic is
//! `texture::apply_q14_fx`'s, integer for integer). Straight and
//! premultiplied RGBA8 match
//! the corresponding CPU APIs, including cropped edge tiles. A tile-coordinate
//! texture atlas holds the tiles a program reads, so a compute invocation can
//! keep its composite in registers through the whole program. No optional GPU
//! features, filtering, sRGB conversion, or between-layer quantization are used.
//!
//! Each composited tile lands in its own `Rgba8Unorm` texture
//! ([`Compositor::output`]), which the window can draw directly (the same
//! format and byte meaning as egui's managed textures); reading it back is a
//! separate step, for tests and for a device other than the window's.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sumi_core::document::{
    EffectSettings, MAP_OFFSET, MAP_SCALE, Op, PROGRAM_DEPTH, SourceData, SourceKind, StrokeCache,
    StrokePreview, TileProgram, Unsupported,
};
use sumi_core::layer::LayerId;
use sumi_core::tile::{TILE, Tile, TileKey};
use sumi_core::{BlendMode, Document};

pub use wgpu::PowerPreference;

const TILE_BYTES: u64 = (TILE * TILE * 8) as u64;
// A software adapter runs every shader instruction on the CPU. Bound
// pending work to 256 source tiles (128 MiB of cold uploads) or as many
// program operations, with a minimum charge for dispatch and clear.
const SOFTWARE_BATCH: usize = 256;
const DISPATCH_COST: usize = 16;
/// Bytes per row of a read-back tile: copies need a multiple of 256.
const READ_ROW: usize = TILE * 4;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no compatible GPU adapter: {0}")]
    NoAdapter(String),
    #[error("unsupported document: {0}")]
    Unsupported(String),
    #[error("GPU error: {0}")]
    Gpu(String),
}

/// Logical allocations, not driver residency or process working set. CPU tile
/// snapshots share the document's pixels until an edit forces copy-on-write.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub uploaded_tiles: usize,
    pub uploaded_bytes: u64,
    pub texture_bytes: u64,
    /// One RGBA8 texture per composited tile.
    pub output_bytes: u64,
    /// CPU-readable staging buffer (only after a read-back).
    pub readback_buffer_bytes: u64,
    pub metadata_bytes: u64,
    pub retained_cpu_tile_bytes: u64,
}

/// What an atlas slot holds: a layer's pixels, its mask or its paper.
type SourceKey = (LayerId, SourceKind);

/// Instructions and distinct atlas sources for one tile in a draw.
pub struct PlannedTile<'a> {
    key: TileKey,
    program: TileProgram<'a>,
    sources: HashSet<SourceKey>,
}

impl PlannedTile<'_> {
    pub fn key(&self) -> TileKey {
        self.key
    }

    pub fn needs_deep(&self) -> bool {
        needs_deep(&self.program)
    }
}

/// Build the instructions once for preflight, batching and submission.
pub fn plan_tiles<'a>(
    doc: &'a Document,
    keys: &[TileKey],
    preview: Option<&'a StrokePreview<'a>>,
    cache: Option<&'a StrokeCache>,
) -> Result<Vec<PlannedTile<'a>>, Unsupported> {
    Ok(keys
        .iter()
        .copied()
        .zip(doc.tile_programs(keys, preview, cache)?)
        .map(|(key, program)| PlannedTile {
            key,
            sources: program
                .sources
                .iter()
                .map(|s| (s.layer, s.kind()))
                .collect(),
            program,
        })
        .collect())
}

#[derive(Clone, Copy)]
struct AtlasLayout {
    columns: u32,
    capacity: u32,
}

impl AtlasLayout {
    fn for_slots(slots: usize, side: u32) -> Option<Self> {
        let count = u32::try_from(slots.max(1)).ok()?;
        if count > side * side {
            return None;
        }
        let columns = count.div_ceil(side);
        Some(Self {
            columns,
            capacity: columns * count.div_ceil(columns),
        })
    }

    fn bytes(self) -> u64 {
        u64::from(self.capacity) * TILE_BYTES
    }
}

enum Snapshot {
    // Retaining a clone is essential: pixels_id alone misses unique-owner edits
    // and allocator address reuse. The clone makes every mutation copy-on-write,
    // but edits never rely on writing a tile in place: strokes build new tiles,
    // and commands that edit in place clone the tile for undo first. So the
    // clone adds no copies; it only keeps old tiles alive until the atlas
    // drops them (within its budget). A content-version id instead was judged
    // not worth the risk of missing an edit.
    Pixels(Tile),
    // Mask tiles are plain boxed values: keep a copy and compare.
    Mask(Box<[f32]>),
    // A layer with effects: the tiles its pixels were worked out from
    // (clones, as for Pixels) and its settings.
    Effected(Box<([Option<Tile>; 9], EffectSettings)>),
    // A folder's paper: texture name, scale and asset folder generation.
    Paper(Box<(String, u16, u64)>),
    // A stroke cache's kept composite: which cache (what it keeps for a
    // level and tile never changes).
    Kept(u64),
}

impl Snapshot {
    fn holds(&self, data: &SourceData<'_>) -> bool {
        match (self, data) {
            (Snapshot::Pixels(a), SourceData::Pixels(b)) => a.shares_pixels(b),
            (Snapshot::Mask(a), SourceData::Mask(b)) => a[..] == b[..],
            (Snapshot::Effected(a), SourceData::Effected(e)) => {
                let (tiles, settings) = &**a;
                tiles.iter().zip(e.tiles()).all(|(a, b)| match (a, b) {
                    (Some(a), Some(b)) => a.shares_pixels(b),
                    (None, None) => true,
                    _ => false,
                }) && *settings == e.settings()
            }
            (Snapshot::Paper(a), SourceData::Paper(p)) => {
                a.0 == p.name && a.1 == p.scale && a.2 == sumi_core::texture::generation()
            }
            (Snapshot::Kept(a), SourceData::Kept(k)) => *a == k.cache.id(),
            _ => false,
        }
    }

    fn of(data: &SourceData<'_>) -> Self {
        match data {
            SourceData::Pixels(t) => Snapshot::Pixels((*t).clone()),
            SourceData::Mask(m) => Snapshot::Mask(m.to_vec().into_boxed_slice()),
            SourceData::Effected(e) => {
                Snapshot::Effected(Box::new((e.tiles().map(|t| t.cloned()), e.settings())))
            }
            SourceData::Paper(p) => Snapshot::Paper(Box::new((
                p.name.to_string(),
                p.scale,
                sumi_core::texture::generation(),
            ))),
            SourceData::Kept(k) => Snapshot::Kept(k.cache.id()),
        }
    }
}

struct Slot {
    slice: u32,
    snapshot: Snapshot,
}

struct Stack {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    capacity: u32,
    columns: u32,
    slots: HashMap<SourceKey, Slot>,
}

struct Readback {
    staging: wgpu::Buffer,
    size: u64,
}

/// A tile's composite as the shader stores it.
struct Output {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (usize, usize),
}

/// A device whose errors are already being watched, before the compositor's
/// pipeline is compiled for it. See [`Compositor::watch`].
pub struct Watched {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter: wgpu::AdapterInfo,
    failure: Arc<Mutex<Option<String>>>,
}

impl Watched {
    /// Compile the pipeline (about a second on a UHD 630).
    pub fn build(self) -> Result<Compositor, Error> {
        let pipeline = build_checked(&self.device, SHALLOW)?;
        Ok(Compositor {
            device: self.device,
            queue: self.queue,
            pipeline,
            deep: None,
            adapter: self.adapter,
            queued_work: 0,
            stacks: HashMap::new(),
            outputs: HashMap::new(),
            readback: None,
            stats: Stats::default(),
            failure: self.failure,
        })
    }
}

/// Reusable device, pipeline, source tile cache, outputs and readback buffer.
/// A cache may be reused across documents; layer id + tile key + retained pixel
/// identity determine uploads. Deleted tiles/layers are evicted on each call.
pub struct Compositor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// For programs with folders nested at most [`SHALLOW`] deep.
    pipeline: wgpu::ComputePipeline,
    /// For deeper ones, made when first needed.
    deep: Option<wgpu::ComputePipeline>,
    adapter: wgpu::AdapterInfo,
    /// Upper bound since the last software batch drain, across draw calls.
    queued_work: usize,
    stacks: HashMap<TileKey, Stack>,
    outputs: HashMap<TileKey, Output>,
    readback: Option<Readback>,
    stats: Stats,
    failure: Arc<Mutex<Option<String>>>,
}

/// The shader's folder stack: a per-invocation array, which D3D keeps in a
/// slow indexable register file. With room for one folder the compiler keeps
/// it in plain registers, and a 50-layer tree refresh took 15 ms instead of
/// 22 (UHD 630, 2026-11-21), so there are two pipelines.
const SHALLOW: usize = 1;

fn build_pipeline(device: &wgpu::Device, depth: usize) -> wgpu::ComputePipeline {
    const MARK: &str = "const DEPTH: u32 = 12u;";
    let source = include_str!("composite.wgsl");
    debug_assert!(source.contains(MARK));
    let source = source.replace(MARK, &format!("const DEPTH: u32 = {depth}u;"));
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("sumi CPU-reference blend formulas"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("sumi layer-tree compositor"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// [`build_pipeline`] with its errors returned. Error scopes are per thread
/// (wgpu's `std` feature), so this may run on any thread, also for the
/// window's device.
fn build_checked(device: &wgpu::Device, depth: usize) -> Result<wgpu::ComputePipeline, Error> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let pipeline = build_pipeline(device, depth);
    let memory_error = pollster::block_on(oom.pop());
    let internal_error = pollster::block_on(internal.pop());
    let validation_error = pollster::block_on(scope.pop());
    match memory_error.or(internal_error).or(validation_error) {
        Some(e) => Err(Error::Gpu(e.to_string())),
        None => Ok(pipeline),
    }
}

/// Whether `program` runs on the pipeline for deep folder stacks, which is
/// compiled only when first needed (see [`Compositor::deep_builder`]).
pub fn needs_deep(program: &TileProgram) -> bool {
    program.depth > SHALLOW
}

/// Compiles the deep-stack pipeline away from the compositor (it takes about
/// as long as the compositor's own startup, ~1 s on a UHD 630).
pub struct DeepBuilder {
    device: wgpu::Device,
}

/// A compiled deep-stack pipeline for [`Compositor::install_deep`].
pub struct DeepPipeline(wgpu::ComputePipeline);

impl DeepBuilder {
    pub fn build(self) -> Result<DeepPipeline, Error> {
        build_checked(&self.device, PROGRAM_DEPTH).map(DeepPipeline)
    }
}

/// The shader's number for a blend mode: `BlendMode`'s declaration order.
fn mode(mode: BlendMode) -> u32 {
    mode as u32
}

/// Tests that create a GPU device hold this so that they take turns.
/// Windows' software renderer, the only adapter on machines without a GPU
/// such as CI runners, can crash when several devices work at once in one
/// process. On such a machine sumi itself only uses the window's device.
#[doc(hidden)]
pub fn device_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every tile of the canvas has a program (nothing the GPU cannot do yet is
/// visible). Only what shows counts: a hidden layer with an effect does not.
pub fn check_supported(doc: &Document) -> Result<(), Error> {
    let (nx, ny) = doc.tile_grid();
    for y in 0..ny {
        for x in 0..nx {
            doc.tile_program((x, y), None)
                .map_err(|e| Error::Unsupported(e.to_string()))?;
        }
    }
    Ok(())
}

/// A program as the shader reads it; `slot` gives a source's packed atlas
/// origin.
fn encode(program: &TileProgram<'_>, slot: impl Fn(u32) -> u32, words: &mut Vec<u32>) {
    const NONE: u32 = u32::MAX;
    let mask = |m: Option<u32>| m.map_or(NONE, &slot);
    for op in &program.ops {
        match *op {
            Op::Layer {
                src,
                mode: m,
                opacity,
            } => words.extend([1, slot(src), mode(m), opacity.to_bits()]),
            Op::Src { src, mask: k } => words.extend([2, slot(src), mask(k)]),
            Op::Clip {
                src,
                mask: k,
                mode: m,
                opacity,
            } => words.extend([3, slot(src), mask(k), mode(m), opacity.to_bits()]),
            Op::Blend { mode: m, opacity } => words.extend([4, mode(m), opacity.to_bits()]),
            Op::PushClear => words.push(5),
            Op::PushCopy => words.push(6),
            Op::PopSrc { mask: k } => words.extend([7, mask(k)]),
            Op::PopClip {
                mask: k,
                mode: m,
                opacity,
            } => words.extend([8, mask(k), mode(m), opacity.to_bits()]),
            Op::PopPass { k, mask: m } => words.extend([9, k.to_bits(), mask(m)]),
            Op::Paper { src, strength, fx } => {
                words.extend([10, slot(src), u32::from(strength), u32::from(fx)])
            }
            Op::Load { src } => words.extend([11, slot(src)]),
            Op::Map { src: [a, b, c] } => words.extend([12, slot(a), slot(b), slot(c)]),
        }
    }
    words.push(0);
}

/// A source's tile as stored in the atlas: pixels as they are, a mask's
/// values × 32768 in every channel (the shader reads red), a layer with
/// effects worked out on the CPU and stored like pixels (each channel on
/// its own: effects may leave color above alpha), paper values 0..=255 as
/// they are. Raw pixel tiles are already the texture's texels, so they are
/// lent instead of copied.
fn source_texels<'a>(data: &SourceData<'a>) -> Cow<'a, [[u16; 4]]> {
    if let SourceData::Pixels(t) = *data {
        return Cow::Borrowed(t.raw());
    }
    Cow::Owned(converted_texels(data))
}

/// The texels of a source that has to be converted. All of them stay alive
/// until the upload loop has written them (a drag's first frame can hold
/// about 100 MiB); converting each just before its `write_texture` would bound
/// that, at the cost of reordering the atlas growth copies, so it was left.
fn converted_texels(data: &SourceData<'_>) -> Vec<[u16; 4]> {
    match data {
        SourceData::Paper(p) => match p.values() {
            Some(v) => v.iter().map(|&g| [u16::from(g); 4]).collect(),
            // the texture went away since the program was made (asset
            // folders changed in between): 128 changes paint the least
            None => vec![[128; 4]; TILE * TILE],
        },
        SourceData::Pixels(t) => t.raw().to_vec(),
        SourceData::Effected(e) => e.with_pixels(|px| {
            px.iter()
                .map(|p| p.map(|v| (v.clamp(0.0, 1.0) * 32768.0 + 0.5) as u16))
                .collect()
        }),
        // a map's numbers offset into 16 bits (they were checked to fit)
        SourceData::Kept(k) if k.is_map() => k
            .pixels()
            .iter()
            .map(|p| {
                p.map(|v| {
                    ((v + MAP_OFFSET) * MAP_SCALE + 0.5).clamp(0.0, f32::from(u16::MAX)) as u16
                })
            })
            .collect(),
        SourceData::Kept(k) => k
            .pixels()
            .iter()
            .map(|p| p.map(|v| (v.clamp(0.0, 1.0) * 32768.0 + 0.5) as u16))
            .collect(),
        SourceData::Mask(m) => m
            .iter()
            .map(|&v| [(v.clamp(0.0, 1.0) * 32768.0).round() as u16; 4])
            .collect(),
    }
}

impl Compositor {
    /// Prefer a hardware adapter of the requested power class. Windows follows
    /// the app's D3D12/GL choice; other platforms use their native wgpu backends.
    /// Device/pipeline startup is separate from frame timing.
    pub fn new(preference: PowerPreference) -> Result<Self, Error> {
        pollster::block_on(Self::new_async(preference))
    }

    async fn new_async(preference: PowerPreference) -> Result<Self, Error> {
        let backends = if cfg!(windows) {
            wgpu::Backends::DX12 | wgpu::Backends::GL
        } else {
            wgpu::Backends::PRIMARY | wgpu::Backends::GL
        };
        let instance = wgpu::Instance::new(
            wgpu::InstanceDescriptor {
                backends,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            }
            .with_env(),
        );
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: preference,
                force_fallback_adapter: false,
                compatible_surface: None,
                ..Default::default()
            })
            .await
            .map_err(|e| Error::NoAdapter(e.to_string()))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("sumi headless compositor"),
                ..Default::default()
            })
            .await
            .map_err(|e| Error::Gpu(e.to_string()))?;
        Self::from_device(device, queue, adapter.get_info())
    }

    /// Share the window's device and queue. The caller retains presentation.
    pub fn from_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        adapter: wgpu::AdapterInfo,
    ) -> Result<Self, Error> {
        Self::watch(device, queue, adapter).build()
    }

    /// The quick first half of [`Self::from_device`]. A device has room for
    /// one error handler, and the last one set wins. The window compiles on a
    /// worker thread and may give a start up for a newer one on the same
    /// device; it calls this on its own thread, so that the handlers are set
    /// in the order of the starts and never by a thread nobody waits for.
    pub fn watch(device: wgpu::Device, queue: wgpu::Queue, adapter: wgpu::AdapterInfo) -> Watched {
        let failure = Arc::new(Mutex::new(None));
        let lost = failure.clone();
        device.set_device_lost_callback(move |reason, message| {
            *lost.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(format!("device lost: {reason:?}: {message}"));
        });
        let errors = failure.clone();
        // wgpu's default handler panics. Keep failures recoverable, including
        // asynchronous errors arriving after the scoped submission finishes.
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            *errors.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
        }));
        Watched {
            device,
            queue,
            adapter,
            failure,
        }
    }

    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        &self.adapter
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Whether programs with deep folder stacks can run without compiling
    /// their pipeline first.
    pub fn has_deep(&self) -> bool {
        self.deep.is_some()
    }

    /// For compiling the deep-stack pipeline on another thread.
    pub fn deep_builder(&self) -> DeepBuilder {
        DeepBuilder {
            device: self.device.clone(),
        }
    }

    pub fn install_deep(&mut self, pipeline: DeepPipeline) {
        self.deep = Some(pipeline.0);
    }

    pub fn health(&self) -> Result<(), Error> {
        match &*self.failure.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(reason) => Err(Error::Gpu(reason.clone())),
            None => Ok(()),
        }
    }

    /// Restrict residency to the caller's visible working set.
    pub fn retain_tiles(&mut self, keys: &[TileKey]) {
        self.stacks.retain(|key, _| keys.contains(key));
        self.outputs.retain(|key, _| keys.contains(key));
        self.update_memory_stats();
    }

    /// Upper bound when only the number of sources is known: all could
    /// be new. The display uses the exact keys in `prepare_atlases`.
    pub fn tile_bytes(&self, key: TileKey, sources: usize) -> u64 {
        let held = self.stacks.get(&key).map_or(0, |s| s.slots.len());
        self.layout(key, held.saturating_add(sources))
            .map_or(u64::MAX, AtlasLayout::bytes)
    }

    fn layout(&self, key: TileKey, slots: usize) -> Option<AtlasLayout> {
        if let Some(s) = self.stacks.get(&key)
            && slots <= s.capacity as usize
        {
            return Some(AtlasLayout {
                columns: s.columns,
                capacity: s.capacity,
            });
        }
        AtlasLayout::for_slots(
            slots,
            self.device.limits().max_texture_dimension_2d / TILE as u32,
        )
    }

    fn planned_layout(&self, tile: &PlannedTile<'_>) -> Option<AtlasLayout> {
        let unused = self.stacks.get(&tile.key).map_or(0, |s| {
            s.slots
                .keys()
                .filter(|id| !tile.sources.contains(id))
                .count()
        });
        self.layout(tile.key, tile.sources.len() + unused)
    }

    /// Bytes drawing `tile` would upload: its sources not resident yet, or
    /// changed since (as `render_planned` decides).
    pub fn upload_bytes(&self, tile: &PlannedTile<'_>) -> u64 {
        let stack = self.stacks.get(&tile.key);
        let new = tile
            .program
            .sources
            .iter()
            .filter(|source| {
                stack.is_none_or(|s| {
                    s.slots
                        .get(&(source.layer, source.kind()))
                        .is_none_or(|slot| !slot.snapshot.holds(&source.data))
                })
            })
            .count();
        new as u64 * TILE_BYTES
    }

    /// Project resident atlas bytes after the draw. Under pressure evict
    /// unreferenced sources before splitting the visible draw into batches.
    pub fn prepare_atlases(
        &mut self,
        doc: &Document,
        preview: Option<&StrokePreview<'_>>,
        tiles: &[PlannedTile<'_>],
        budget: u64,
    ) -> Result<HashMap<TileKey, u64>, Error> {
        self.prune_sources(doc, preview);
        let mut bytes: HashMap<_, _> = self
            .stacks
            .iter()
            .map(|(&key, s)| (key, u64::from(s.capacity) * TILE_BYTES))
            .collect();
        let mut exceeds_device = false;
        for t in tiles {
            let layout = self.planned_layout(t);
            exceeds_device |= layout.is_none();
            bytes.insert(t.key, layout.map_or(u64::MAX, AtlasLayout::bytes));
        }
        if exceeds_device || bytes.values().copied().fold(0u64, u64::saturating_add) > budget {
            let side = self.device.limits().max_texture_dimension_2d / TILE as u32;
            for t in tiles {
                let minimal = AtlasLayout::for_slots(t.sources.len(), side)
                    .filter(|l| l.bytes() <= budget)
                    .ok_or_else(|| Error::Unsupported("one stack exceeds atlas limits".into()))?;
                if bytes[&t.key] <= minimal.bytes() {
                    continue;
                }
                if let Some(stack) = self.stacks.get_mut(&t.key) {
                    stack.slots.retain(|id, _| t.sources.contains(id));
                    if stack.capacity > minimal.capacity {
                        // The padded texture itself is too large; release it.
                        self.stacks.remove(&t.key);
                    }
                }
                bytes.insert(t.key, minimal.bytes());
            }
        }
        Ok(bytes)
    }

    /// Drop resident sources/output, but keep device and compiled shader. Used
    /// by cold-frame benchmarks and available for explicit memory pressure.
    pub fn clear_cache(&mut self) {
        self.stacks.clear();
        self.outputs.clear();
        self.readback = None;
        self.stats = Stats::default();
    }

    /// Wait until the GPU has done everything submitted (for timing).
    pub fn finish(&self) -> Result<(), Error> {
        self.wait()
    }

    fn wait(&self) -> Result<(), Error> {
        self.health()?;
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(5)),
            })
            .map_err(|e| Error::Gpu(e.to_string()))?;
        self.health()
    }

    /// Render the complete canvas, including upload, synchronization, readback
    /// and row assembly. Source pixels remain cached between calls.
    pub fn render_rgba8(&mut self, doc: &Document) -> Result<Vec<u8>, Error> {
        let keys: Vec<_> = (0..doc.height.div_ceil(TILE as u32))
            .flat_map(|y| (0..doc.width.div_ceil(TILE as u32)).map(move |x| (x as i32, y as i32)))
            .collect();
        let tiles = self.render_tiles_rgba8(doc, &keys)?;
        let mut out = vec![0; doc.width as usize * doc.height as usize * 4];
        for (key, tile) in keys.into_iter().zip(tiles) {
            let (w, h) = doc.tile_extent(key);
            for y in 0..h {
                let dst =
                    ((key.1 as usize * TILE + y) * doc.width as usize + key.0 as usize * TILE) * 4;
                out[dst..dst + w * 4].copy_from_slice(&tile[y * w * 4..(y + 1) * w * 4]);
            }
        }
        Ok(out)
    }

    /// Only requested tiles are uploaded/composited/read back. This permits a
    /// fair dirty-tile comparison with the CPU API. Keys must be inside canvas;
    /// duplicates are allowed and results follow input order. Changes elsewhere
    /// are detected when those tiles are next requested.
    pub fn render_tiles_rgba8(
        &mut self,
        doc: &Document,
        keys: &[TileKey],
    ) -> Result<Vec<Vec<u8>>, Error> {
        self.render_tiles(doc, keys, None, false)
    }

    /// Display pixels, rounded directly from the float composite just like
    /// `Document::render_tiles_premul8` (no lossy straight-alpha round trip).
    pub fn render_tiles_premul8(
        &mut self,
        doc: &Document,
        keys: &[TileKey],
    ) -> Result<Vec<Vec<u8>>, Error> {
        self.render_tiles(doc, keys, None, true)
    }

    /// [`Self::render_tiles_premul8`] with a stroke (or other one-layer)
    /// preview shown on its layer, as `Document::render_tiles_premul8`.
    /// With `cache` (made from `doc` for the previewed layer) only the live
    /// part of each level is composited; the rest comes from composites the
    /// cache keeps, uploaded once.
    pub fn render_tiles_premul8_with(
        &mut self,
        doc: &Document,
        keys: &[TileKey],
        preview: Option<&StrokePreview<'_>>,
        cache: Option<&StrokeCache>,
    ) -> Result<Vec<Vec<u8>>, Error> {
        self.scoped(|gpu| {
            gpu.render_inner(doc, keys, preview, cache, true)?;
            gpu.read_inner(keys)
        })
    }

    /// Composite `keys` into their output textures ([`Self::output`]),
    /// premultiplied as [`Self::render_tiles_premul8_with`], without reading
    /// anything back. The window sees the result on the same queue. Hardware
    /// submission is asynchronous. Software adapters pace large batches.
    pub fn render_tiles_to_textures(
        &mut self,
        doc: &Document,
        keys: &[TileKey],
        preview: Option<&StrokePreview<'_>>,
        cache: Option<&StrokeCache>,
    ) -> Result<(), Error> {
        self.scoped(|gpu| gpu.render_inner(doc, keys, preview, cache, true))
    }

    /// The `Rgba8Unorm` texture holding a tile's last composite (the tile's
    /// extent). It is replaced only when the tile's size changes or the
    /// tile leaves the cache ([`Self::retain_tiles`], [`Self::clear_cache`]).
    pub fn output(&self, key: TileKey) -> Option<(&wgpu::Texture, &wgpu::TextureView)> {
        self.outputs.get(&key).map(|o| (&o.texture, &o.view))
    }

    /// The last composites of `keys`, in order, as RGBA8 rows of the tile's
    /// width. Waits for the GPU.
    pub fn read_outputs(&mut self, keys: &[TileKey]) -> Result<Vec<Vec<u8>>, Error> {
        self.scoped(|gpu| gpu.read_inner(keys))
    }

    fn render_tiles(
        &mut self,
        doc: &Document,
        keys: &[TileKey],
        preview: Option<&StrokePreview<'_>>,
        premul: bool,
    ) -> Result<Vec<Vec<u8>>, Error> {
        self.scoped(|gpu| {
            gpu.render_inner(doc, keys, preview, None, premul)?;
            gpu.read_inner(keys)
        })
    }

    /// Run `f` inside error scopes; a failure drops the cached tiles.
    fn scoped<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        self.health()?;
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let oom = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let result = f(self);
        let memory_error = pollster::block_on(oom.pop());
        let internal_error = pollster::block_on(internal.pop());
        let validation_error = pollster::block_on(validation.pop());
        if let Some(e) = memory_error.or(internal_error).or(validation_error) {
            self.clear_cache();
            return Err(Error::Gpu(e.to_string()));
        }
        if result.is_err() {
            self.clear_cache();
        }
        result
    }

    /// Submit the instructions used for atlas preflight, after restricting
    /// residency to the batch. Output textures can be read with `read_outputs`.
    pub fn render_planned(
        &mut self,
        doc: &Document,
        tiles: &[PlannedTile<'_>],
    ) -> Result<(), Error> {
        self.scoped(|gpu| gpu.draw_programs(doc, tiles, true))
    }

    fn render_inner(
        &mut self,
        doc: &Document,
        keys: &[TileKey],
        preview: Option<&StrokePreview<'_>>,
        cache: Option<&StrokeCache>,
        premul: bool,
    ) -> Result<(), Error> {
        for &key in keys {
            if key.0 < 0
                || key.1 < 0
                || key.0 as u64 * TILE as u64 >= u64::from(doc.width)
                || key.1 as u64 * TILE as u64 >= u64::from(doc.height)
            {
                return Err(Error::Unsupported(format!("tile {key:?} outside canvas")));
            }
        }
        let tiles =
            plan_tiles(doc, keys, preview, cache).map_err(|e| Error::Unsupported(e.to_string()))?;
        self.prepare_atlases(doc, preview, &tiles, u64::MAX)?;
        self.draw_programs(doc, &tiles, premul)
    }

    fn prune_sources(&mut self, doc: &Document, preview: Option<&StrokePreview<'_>>) {
        // Keep the tiles of hidden layers too (showing a layer again must
        // not upload it again); drop what no layer has any more.
        let layers: HashMap<_, _> = doc.walk().into_iter().map(|l| (l.id, l)).collect();
        self.stacks.retain(|&key, stack| {
            stack.slots.retain(|&(id, kind), _| {
                let live = preview.filter(|p| p.layer == id);
                layers.get(&id).is_some_and(|l| match kind {
                    SourceKind::Mask => {
                        live.is_some_and(|p| p.mask.contains_key(&key))
                            || l.mask.as_ref().is_some_and(|m| m.hide.tile(key).is_some())
                    }
                    SourceKind::Pixels => {
                        live.is_some_and(|p| p.tiles.contains_key(&key))
                            || l.tiles.contains_key(&key)
                    }
                    SourceKind::Paper => l.props.paper.is_some(),
                    // replaced when another cache's composites come
                    SourceKind::Kept { .. } => true,
                })
            });
            key.0 >= 0
                && key.1 >= 0
                && key.0 as u64 * (TILE as u64) < u64::from(doc.width)
                && key.1 as u64 * (TILE as u64) < u64::from(doc.height)
                && !stack.slots.is_empty()
        });
        self.outputs.retain(|key, out| {
            key.0 >= 0
                && key.1 >= 0
                && key.0 as u64 * (TILE as u64) < u64::from(doc.width)
                && key.1 as u64 * (TILE as u64) < u64::from(doc.height)
                && out.size == doc.tile_extent(*key)
        });
    }

    fn draw_programs(
        &mut self,
        doc: &Document,
        tiles: &[PlannedTile<'_>],
        premul: bool,
    ) -> Result<(), Error> {
        self.stats = Stats::default();
        let mut start = 0;
        if self.adapter.device_type == wgpu::DeviceType::Cpu {
            // Split between whole tile programs. Layer order, rounding,
            // atlas ownership and the five-second limit on each wait stay
            // the same. A single large tile always makes progress.
            for (i, tile) in tiles.iter().enumerate() {
                let cost = tile
                    .program
                    .ops
                    .len()
                    .max(tile.program.sources.len())
                    .max(DISPATCH_COST);
                if self.queued_work != 0 && self.queued_work + cost > SOFTWARE_BATCH {
                    if start < i {
                        self.draw_batch(doc, &tiles[start..i], premul)?;
                    }
                    self.wait()?;
                    self.queued_work = 0;
                    start = i;
                }
                self.queued_work += cost;
            }
        }
        if start < tiles.len() {
            self.draw_batch(doc, &tiles[start..], premul)?;
        }
        self.update_memory_stats();
        Ok(())
    }

    fn draw_batch(
        &mut self,
        doc: &Document,
        tiles: &[PlannedTile<'_>],
        premul: bool,
    ) -> Result<(), Error> {
        for tile in tiles {
            let key = tile.key;
            let (w, h) = doc.tile_extent(key);
            if w == 0 || h == 0 || key.0 < 0 || key.1 < 0 {
                return Err(Error::Unsupported(format!("tile {key:?} outside canvas")));
            }
            self.outputs.entry(key).or_insert_with(|| {
                let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("sumi composited tile"),
                    size: wgpu::Extent3d {
                        width: w as u32,
                        height: h as u32,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::STORAGE_BINDING
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let view = texture.create_view(&Default::default());
                Output {
                    texture,
                    view,
                    size: (w, h),
                }
            });
        }
        let mut uploads = Vec::new();
        let mut old_textures = Vec::new();
        for tile in tiles {
            let key = tile.key;
            let program = &tile.program;
            let AtlasLayout { columns, capacity } = self
                .planned_layout(tile)
                .ok_or_else(|| Error::Unsupported("too many sources for texture atlas".into()))?;
            if self.stacks.get(&key).is_none_or(|s| s.capacity < capacity) {
                let rows = capacity / columns;
                let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("sumi resident u16 layer tiles"),
                    size: wgpu::Extent3d {
                        width: TILE as u32 * columns,
                        height: TILE as u32 * rows,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba16Uint,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_DST
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    ..Default::default()
                });
                // Required on the tested UHD 630 / DX12 driver: full texture
                // uploads alone left stale heap contents after reallocation.
                // An explicit render clear before the first copy fixes this.
                // Keep this even though wgpu normally handles initialization.
                let mut initialize = self.device.create_command_encoder(&Default::default());
                {
                    let _pass = initialize.begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    });
                }
                self.queue.submit([initialize.finish()]);
                // Grow on the GPU: adding a layer must not re-upload unchanged
                // tiles. Stable layer-id slots also survive stack reordering.
                let slots = if let Some(old) = self.stacks.remove(&key) {
                    let mut copy = self.device.create_command_encoder(&Default::default());
                    for slot in old.slots.values() {
                        copy.copy_texture_to_texture(
                            wgpu::TexelCopyTextureInfo {
                                origin: wgpu::Origin3d {
                                    x: slot.slice % old.columns * 256,
                                    y: slot.slice / old.columns * 256,
                                    z: 0,
                                },
                                ..old.texture.as_image_copy()
                            },
                            wgpu::TexelCopyTextureInfo {
                                origin: wgpu::Origin3d {
                                    x: slot.slice % columns * 256,
                                    y: slot.slice / columns * 256,
                                    z: 0,
                                },
                                ..texture.as_image_copy()
                            },
                            wgpu::Extent3d {
                                width: 256,
                                height: 256,
                                depth_or_array_layers: 1,
                            },
                        );
                    }
                    self.queue.submit([copy.finish()]);
                    old_textures.push(old.texture);
                    old.slots
                } else {
                    HashMap::new()
                };
                self.stacks.insert(
                    key,
                    Stack {
                        texture,
                        view,
                        capacity,
                        columns,
                        slots,
                    },
                );
            }
            let stack = self.stacks.get_mut(&key).unwrap();
            for source in &program.sources {
                let id = (source.layer, source.kind());
                if stack
                    .slots
                    .get(&id)
                    .is_some_and(|s| s.snapshot.holds(&source.data))
                {
                    continue;
                }
                let slice = stack.slots.get(&id).map_or_else(
                    || {
                        (0..stack.capacity)
                            .find(|i| stack.slots.values().all(|s| s.slice != *i))
                            .unwrap()
                    },
                    |s| s.slice,
                );
                uploads.push((key, slice, source_texels(&source.data)));
                stack.slots.insert(
                    id,
                    Slot {
                        slice,
                        snapshot: Snapshot::of(&source.data),
                    },
                );
                self.stats.uploaded_tiles += 1;
                self.stats.uploaded_bytes += TILE_BYTES;
            }
        }
        // wgpu stages these itself: nothing waits for the GPU.
        for (key, slice, texels) in &uploads {
            let stack = &self.stacks[key];
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &stack.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: slice % stack.columns * 256,
                        y: slice / stack.columns * 256,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(2048),
                    rows_per_image: Some(256),
                },
                wgpu::Extent3d {
                    width: 256,
                    height: 256,
                    depth_or_array_layers: 1,
                },
            );
        }
        if self.deep.is_none() && tiles.iter().any(PlannedTile::needs_deep) {
            self.deep = Some(build_pipeline(&self.device, PROGRAM_DEPTH));
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut dispatch_resources = Vec::new();
        let paper = doc.paper_color();
        for tile in tiles {
            let key = tile.key;
            let program = &tile.program;
            let (w, h) = doc.tile_extent(key);
            let stack = &self.stacks[&key];
            let mut words = Vec::<u32>::with_capacity(9 + program.ops.len() * 4);
            words.extend(paper.map(f32::to_bits));
            // the third word is unused (it was an output offset)
            words.extend([w as u32, h as u32, 0, u32::from(premul)]);
            let slot = |i: u32| {
                let source = &program.sources[i as usize];
                let s = &stack.slots[&(source.layer, source.kind())];
                (s.slice % stack.columns * 256) | ((s.slice / stack.columns * 256) << 16)
            };
            encode(program, slot, &mut words);
            // the shader's struct is 48 bytes at least
            words.resize(words.len().max(12), 0);
            // DeviceExt::create_buffer_init unwraps its mapping result and
            // panics on a lost device, even inside an error scope.
            let params = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sumi tile stack metadata"),
                size: (words.len() * 4) as u64,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: true,
            });
            {
                let mut mapped = params
                    .get_mapped_range_mut(..)
                    .map_err(|e| Error::Gpu(e.to_string()))?;
                mapped.copy_from_slice(bytemuck::cast_slice(&words));
            }
            params.unmap();
            self.stats.metadata_bytes += (words.len() * 4) as u64;
            let pipeline = match self.deep.as_ref() {
                Some(deep) if program.depth > SHALLOW => deep,
                _ => &self.pipeline,
            };
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sumi tile stack"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&stack.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&self.outputs[&key].view),
                    },
                ],
            });
            dispatch_resources.push((params, group, pipeline.clone(), (w, h)));
        }
        // one pass for every tile (each tile reads and writes only its own
        // textures)
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            for (_, group, pipeline, (w, h)) in &dispatch_resources {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.dispatch_workgroups((*w as u32).div_ceil(8), (*h as u32).div_ceil(8), 1);
            }
        }
        self.queue.submit([encoder.finish()]);
        drop(dispatch_resources);
        drop(old_textures);
        Ok(())
    }

    fn read_inner(&mut self, keys: &[TileKey]) -> Result<Vec<Vec<u8>>, Error> {
        let mut placed = Vec::with_capacity(keys.len());
        let mut bytes = 0u64;
        for key in keys {
            let out = self
                .outputs
                .get(key)
                .ok_or_else(|| Error::Unsupported(format!("tile {key:?} was not rendered")))?;
            placed.push((bytes, out.size));
            bytes += (READ_ROW * out.size.1) as u64;
        }
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        if bytes > self.device.limits().max_buffer_size {
            return Err(Error::Unsupported(
                "readback exceeds device buffer limit; request fewer tiles".into(),
            ));
        }
        if self.readback.as_ref().is_none_or(|r| r.size != bytes) {
            self.readback = Some(Readback {
                staging: self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("sumi RGBA8 readback"),
                    size: bytes,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                size: bytes,
            });
        }
        let staging = &self.readback.as_ref().unwrap().staging;
        let mut encoder = self.device.create_command_encoder(&Default::default());
        for (key, &(offset, (w, h))) in keys.iter().zip(&placed) {
            encoder.copy_texture_to_buffer(
                self.outputs[key].texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(READ_ROW as u32),
                        rows_per_image: Some(h as u32),
                    },
                },
                wgpu::Extent3d {
                    width: w as u32,
                    height: h as u32,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::sync_channel(1);
        staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = sender.send(r);
        });
        self.wait()?;
        self.queued_work = 0;
        receiver
            .recv()
            .map_err(|e| Error::Gpu(e.to_string()))?
            .map_err(|e| Error::Gpu(e.to_string()))?;
        let mapped = staging
            .slice(..)
            .get_mapped_range()
            .map_err(|e| Error::Gpu(e.to_string()))?;
        let result = placed
            .iter()
            .map(|&(offset, (w, h))| {
                let mut tile = Vec::with_capacity(w * h * 4);
                for y in 0..h {
                    let row = offset as usize + y * READ_ROW;
                    tile.extend_from_slice(&mapped[row..row + w * 4]);
                }
                tile
            })
            .collect();
        drop(mapped);
        staging.unmap();
        self.update_memory_stats();
        Ok(result)
    }

    fn update_memory_stats(&mut self) {
        self.stats.texture_bytes = self
            .stacks
            .values()
            .map(|s| u64::from(s.capacity) * TILE_BYTES)
            .sum();
        self.stats.retained_cpu_tile_bytes = self
            .stacks
            .values()
            .map(|s| s.slots.len() as u64 * TILE_BYTES)
            .sum();
        self.stats.output_bytes = self
            .outputs
            .values()
            .map(|o| (o.size.0 * o.size.1 * 4) as u64)
            .sum();
        self.stats.readback_buffer_bytes = self.readback.as_ref().map_or(0, |r| r.size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_layout_includes_padding_and_enforces_both_dimensions() {
        for (slots, columns, capacity) in
            [(0, 1, 1), (4, 1, 4), (5, 2, 6), (13, 4, 16), (16, 4, 16)]
        {
            let l = AtlasLayout::for_slots(slots, 4).unwrap();
            assert_eq!((l.columns, l.capacity), (columns, capacity));
        }
        assert!(AtlasLayout::for_slots(17, 4).is_none());
        assert!(AtlasLayout::for_slots(usize::MAX, 4).is_none());
    }

    #[test]
    fn software_batches_preserve_preview_order_and_residency() {
        let _turn = device_test_lock();
        let mut gpu = match Compositor::new(PowerPreference::LowPower) {
            Ok(gpu) => gpu,
            Err(Error::NoAdapter(reason)) => {
                eprintln!("SKIP software batching test: {reason}");
                return;
            }
            Err(e) => panic!("{e}"),
        };
        // Exercise the same scheduling policy on hardware CI as on WARP.
        gpu.adapter.device_type = wgpu::DeviceType::Cpu;
        let count = SOFTWARE_BATCH / DISPATCH_COST + 2;
        let mut doc = Document::new(((count - 1) * TILE + 3) as u32, 7, None).unwrap();
        let mut keys: Vec<_> = (0..count as i32).map(|x| (x, 0)).collect();
        for &(x, y) in &keys {
            doc.layers[0]
                .tiles
                .insert((x, y), Tile::filled([x as f32 / 64.0, 0.25, 0.0, 1.0]));
        }
        let last = keys[count - 1];
        keys.extend([keys[0], last]);
        gpu.render_tiles_to_textures(&doc, &keys, None, None)
            .unwrap();
        assert_eq!(gpu.stats().uploaded_tiles, count);
        assert_eq!(gpu.stats().uploaded_bytes, count as u64 * TILE_BYTES);
        assert!(gpu.queued_work > 0 && gpu.queued_work <= SOFTWARE_BATCH);
        let normal = doc.render_tiles_premul8(&keys, None, None);
        assert_eq!(gpu.read_outputs(&keys).unwrap(), normal);

        // Change one tile on each side of the split, including a cropped
        // edge. Two calls also have to account for outstanding work.
        let tiles = [keys[0], last]
            .map(|key| (key, Tile::filled([0.5, 0.0, 0.25, 1.0])))
            .into();
        let preview = StrokePreview {
            layer: doc.layers[0].id,
            tiles: &tiles,
            mask: &HashMap::new(),
        };
        let plans = plan_tiles(&doc, &keys, Some(&preview), None).unwrap();
        let (first, rest) = plans.split_at(count - 2);
        gpu.render_planned(&doc, first).unwrap();
        assert_eq!(gpu.stats().uploaded_tiles, 1);
        assert_eq!(gpu.queued_work, SOFTWARE_BATCH);
        gpu.render_planned(&doc, rest).unwrap();
        assert_eq!(gpu.queued_work, rest.len() * DISPATCH_COST);
        assert_eq!(gpu.stats().uploaded_tiles, 1);
        let expected = doc.render_tiles_premul8(&keys, Some(&preview), None);
        assert_eq!(gpu.read_outputs(&keys).unwrap(), expected);
        assert_eq!(
            gpu.render_tiles_premul8_with(&doc, &keys, Some(&preview), None)
                .unwrap(),
            expected
        );
        assert_eq!(gpu.stats().uploaded_tiles, 0);
        assert_eq!(gpu.render_tiles_premul8(&doc, &keys).unwrap(), normal);
        assert_eq!(gpu.stats().uploaded_tiles, 2);
    }

    #[test]
    fn lost_device_returns_an_error() {
        let _turn = device_test_lock();
        let mut gpu = match Compositor::new(PowerPreference::LowPower) {
            Ok(gpu) => gpu,
            Err(Error::NoAdapter(reason)) => {
                eprintln!("SKIP lost device test: {reason}");
                return;
            }
            Err(e) => panic!("{e}"),
        };
        let doc = Document::new(2, 2, None).unwrap();
        gpu.render_tiles_premul8(&doc, &[(0, 0)]).unwrap();
        gpu.device.destroy();
        assert!(matches!(
            gpu.render_tiles_premul8(&doc, &[(0, 0)]),
            Err(Error::Gpu(_))
        ));
    }
}

#[cfg(test)]
mod watch_tests {
    use super::*;

    /// UC-28: a start given up for a newer one finishes last. Errors of the
    /// shared device must still reach the newer compositor.
    #[test]
    fn a_stale_start_does_not_take_the_error_handler() {
        let _turn = device_test_lock();
        let Ok(first) = Compositor::new(PowerPreference::None) else {
            eprintln!("no GPU adapter: skipped");
            return;
        };
        let watch = || {
            Compositor::watch(
                first.device.clone(),
                first.queue.clone(),
                first.adapter.clone(),
            )
        };
        let stale = watch();
        let live = watch().build().unwrap();
        let _stale = stale.build().unwrap();
        assert!(live.health().is_ok());
        // more than any device allows, outside an error scope
        let _too_large = first.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::MAX / 2,
            usage: wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        assert!(live.health().is_err());
    }
}
