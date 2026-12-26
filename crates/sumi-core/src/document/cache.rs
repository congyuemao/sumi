//! Showing a stroke quickly on a document with many layers: while a stroke
//! is drawn only its layer changes. On every level of the layer tree from
//! the top down to the stroke's layer (the top level, then each folder it
//! is in), what lies below the stroke's part of that level is composited
//! once per tile and kept. What lies above it is kept too, as far as it
//! can be: a run of layers whose blend modes are linear in the backdrop
//! (Normal, Multiply, Screen, Exclusion, Hard Light) turns any backdrop
//! pixel into `color' = p·color + q·alpha + r`, `alpha' = u·alpha + 1 − u`,
//! so it is kept as those numbers per pixel (as one image to lay "over"
//! when every layer in the run is Normal). Layers from just above the
//! stroke's part up to the last layer with any other mode are composited
//! each time. Each refresh composites only the stroke's own part (its
//! layer with its clipping group) through the levels.
//!
//! The cache is only valid for the document it was made from: drop it when
//! the document changes (the GUI keys it by `Editor::state_id`).
//!
//! The GPU display uses the same kept composites through tile programs
//! (`Document::tile_program_cached`): the kept "below" of a level replaces
//! the backdrop, a kept "above" that is one image goes on as a Normal layer,
//! a kept map goes over in three parts (see [`MAP_OFFSET`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::{Document, Rcx, group_source, render_group, render_layers, touches};
use crate::blend::BlendMode;
use crate::layer::{Layer, LayerId};
use crate::tile::{Px, TILE, TileKey};

/// One level of the tree on the way to the stroke's layer.
struct Level {
    /// The sibling list (identified by address and length: the document
    /// does not change while the cache lives).
    ptr: usize,
    len: usize,
    /// Siblings `live.0..live.1` are composited each time.
    live: (usize, usize),
    /// Siblings `live.1..kept` are composited each time too (some blend
    /// mode among them is not linear in the backdrop); `kept..` are kept.
    kept: usize,
    /// Every kept layer blends Normal (kept as one image laid "over").
    flat: bool,
}

/// A run of layers above the stroke's part, per pixel: `[p0, p1, p2, q0,
/// q1, q2, r0, r1, r2, u]` (see the module docs).
type Affine = [f32; 10];

const IDENTITY: Affine = [1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// A kept map's numbers as the GPU stores them, in 16 bits each:
/// `(v + MAP_OFFSET) × MAP_SCALE`, so values from −4 up to just below 4 in
/// steps of 1/8192 (the coefficients stay within ±1 or so; the error this
/// leaves in a channel is below 1/4000). A map with a number outside is
/// not given to the GPU.
pub const MAP_OFFSET: f32 = 4.0;
pub const MAP_SCALE: f32 = 8192.0;

fn map_fits(m: &[Affine]) -> bool {
    let top = (u16::MAX as f32 - 0.5) / MAP_SCALE - MAP_OFFSET;
    m.iter()
        .flatten()
        .all(|&v| (-MAP_OFFSET..=top).contains(&v))
}

/// What the kept layers above a level are on one tile, for the GPU.
pub(super) enum KeptAbove {
    Nothing,
    /// One image laid "over" (part 1 of [`StrokeCache::kept`]).
    Over,
    /// A map of the backdrop (parts 2, 3 and 4).
    Map,
}

/// The kept layers above, on one tile.
#[derive(Clone)]
enum Above {
    /// Nothing there: the backdrop stays as it is.
    Nothing,
    /// Every kept layer is Normal: their premultiplied image, laid "over".
    Over(Arc<[Px]>),
    /// Linear in the backdrop (and whether its numbers fit the GPU's
    /// encoding).
    Map(Arc<[Affine]>, bool),
}

/// Kept composites by (level, tile).
type Kept<T> = HashMap<(usize, TileKey), T>;

/// A kept "below" by (level, tile, pixels): the whole tile (what the GPU
/// takes), or one strip of it when the CPU composites in strips (a
/// "below" starts from the backdrop coming in, which a strip has only its
/// part of).
type BelowKey = (usize, TileKey, std::ops::Range<usize>);

/// The whole tile's pixel range.
const WHOLE: std::ops::Range<usize> = 0..TILE * TILE;

/// Each CPU worker renders one tile in strips. Resolve the shared "above"
/// once per level and tile, including misses over budget. No entry survives
/// into the next tile and no lock or Arc clone is needed on later strips.
pub(super) struct TileCache<'a> {
    pub(super) stroke: &'a StrokeCache,
    above: Vec<std::cell::OnceCell<Option<Above>>>,
}

#[derive(Default)]
struct Entries {
    below: HashMap<BelowKey, Arc<[Px]>>,
    above: Kept<Above>,
    bytes: usize,
}

/// How much memory the kept composites may take in all (a huge stroke, or
/// a filter previewed on a whole layer, over a huge canvas): beyond it the
/// rest is composited each time.
const BUDGET: usize = 768 << 20;

/// Composites kept for strokes on one layer (see the module docs).
pub struct StrokeCache {
    /// Unique among the caches made in this process (what the GPU keeps
    /// its uploads of kept composites by).
    id: u64,
    layer: LayerId,
    path: Vec<usize>,
    threshold_above: bool,
    levels: Vec<Level>,
    entries: Mutex<Entries>,
    budget: usize,
}

impl StrokeCache {
    fn entries(&self) -> std::sync::MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Opacity and blend edits on the live layer can reuse this cache.
    // Read its current mode even when everything around it is unchanged.
    pub(super) fn needs_plain(&self, doc: &Document) -> bool {
        self.threshold_above
            || doc
                .at_path(&self.path)
                .is_none_or(|l| threshold(l.props.blend))
    }

    /// The layer the cache is for.
    pub fn layer(&self) -> LayerId {
        self.layer
    }

    /// Unique among the caches made in this process.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// A level's plan: siblings `live.0..live.1` are the live part, `kept..`
    /// are kept (as one image laid "over" when `flat`).
    pub(super) fn plan(&self, level: usize) -> ((usize, usize), usize, bool) {
        let lv = &self.levels[level];
        (lv.live, lv.kept, lv.flat)
    }

    /// The kept layers below a level's live part at `key`, composited onto
    /// the backdrop `incoming` once (`None` over the memory budget).
    pub(super) fn kept_below(
        &self,
        level: usize,
        key: TileKey,
        below: &[Layer],
        incoming: &Incoming,
        cx: &Rcx<'_>,
    ) -> Option<Arc<[Px]>> {
        self.below((level, key, WHOLE), || {
            let mut b = match incoming {
                Incoming::Fill(p) => vec![*p; TILE * TILE],
                Incoming::Pixels(px) => px.to_vec(),
            };
            in_strips(&plain(cx), |span, cx| {
                render_layers(below, key, &mut b[span], cx)
            });
            b
        })
    }

    /// The kept layers above a level at `key` (`kept`, everything from the
    /// level's kept part up): `None` when they are not kept (over the
    /// memory budget, or a map the GPU cannot store).
    pub(super) fn kept_above(
        &self,
        level: usize,
        key: TileKey,
        kept: &[Layer],
        cx: &Rcx<'_>,
    ) -> Option<KeptAbove> {
        let lv = &self.levels[level];
        match self.above((level, key), || make_above(lv, kept, key, &plain(cx)))? {
            Above::Nothing => Some(KeptAbove::Nothing),
            Above::Over(_) => Some(KeptAbove::Over),
            Above::Map(_, true) => Some(KeptAbove::Map),
            Above::Map(_, false) => None,
        }
    }

    /// A kept composite made by [`Self::kept_below`] or [`Self::kept_above`]:
    /// part 0 is the "below", 1 the image "above", 2 to 4 a map above as
    /// `[p0, p1, p2, q0]`, `[q1, q2, r0, r1]`, `[r2, u, 0, 0]` (see the
    /// module docs). Transparent (zero) if it is not there.
    pub fn kept(&self, level: usize, key: TileKey, part: u8) -> Arc<[Px]> {
        let found = if part == 0 {
            self.entries().below.get(&(level, key, WHOLE)).cloned()
        } else {
            let above = self.entries().above.get(&(level, key)).cloned();
            match (above, part) {
                (Some(Above::Over(px)), 1) => Some(px),
                (Some(Above::Map(m, _)), 2..=4) => {
                    // A 1 MiB copy per part, but the GPU asks once per tile
                    // when a drag starts (its atlas keeps it after), and
                    // making the map cost far more; reading the map in place
                    // was checked and judged not worth a second accessor.
                    let at = usize::from(part - 2) * 4;
                    Some(
                        m.iter()
                            .map(|a| std::array::from_fn(|c| a.get(at + c).copied().unwrap_or(0.0)))
                            .collect(),
                    )
                }
                _ => None,
            }
        };
        found.unwrap_or_else(|| vec![[0.0; 4]; TILE * TILE].into())
    }

    /// Which level a sibling list is.
    pub(super) fn level_of(&self, layers: &[Layer]) -> Option<usize> {
        let (ptr, len) = (layers.as_ptr() as usize, layers.len());
        self.levels
            .iter()
            .position(|l| l.ptr == ptr && l.len == len)
    }

    /// The kept layers below at `at`; `None` when they are not kept (over
    /// the memory budget) and must be composited.
    fn below(&self, at: BelowKey, make: impl FnOnce() -> Vec<Px>) -> Option<Arc<[Px]>> {
        self.get_or_make(
            |e| &mut e.below,
            at,
            || {
                let b: Arc<[Px]> = make().into();
                let bytes = std::mem::size_of_val(&b[..]);
                (b, bytes)
            },
        )
    }

    /// The kept layers above at `at`; `None` when they are not kept (over
    /// the memory budget) and must be composited.
    fn above(&self, at: (usize, TileKey), make: impl FnOnce() -> Above) -> Option<Above> {
        self.get_or_make(
            |e| &mut e.above,
            at,
            || {
                let a = make();
                let bytes = match &a {
                    Above::Nothing => 0,
                    Above::Over(px) => std::mem::size_of_val(&px[..]),
                    Above::Map(m, _) => std::mem::size_of_val(&m[..]),
                };
                (a, bytes)
            },
        )
    }

    /// `make` runs outside the lock, so two threads missing the same key
    /// would both build it. Rendering never does that: `par_tiles` gives each
    /// tile key to one worker, which renders that tile's strips in order, and
    /// one thread drives a cache at a time (the filter preview has its own).
    /// Only the tests race on purpose; no single-flight guard is needed.
    fn get_or_make<K: std::hash::Hash + Eq, T: Clone>(
        &self,
        map: impl Fn(&mut Entries) -> &mut HashMap<K, T>,
        at: K,
        make: impl FnOnce() -> (T, usize),
    ) -> Option<T> {
        {
            let mut entries = self.entries();
            if let Some(entry) = map(&mut entries).get(&at) {
                return Some(entry.clone());
            }
            if entries.bytes >= self.budget {
                return None;
            }
        }
        let (value, bytes) = make();
        let mut entries = self.entries();
        if let Some(entry) = map(&mut entries).get(&at) {
            return Some(entry.clone());
        }
        if bytes > self.budget - entries.bytes {
            return None;
        }
        map(&mut entries).insert(at, value.clone());
        entries.bytes += bytes;
        Some(value)
    }
}

/// The backdrop a level's composite starts from (for its kept "below").
#[derive(Clone)]
pub(super) enum Incoming {
    /// One color everywhere: the paper at the top, transparent in a folder.
    Fill(Px),
    Pixels(Arc<[Px]>),
}

/// Rendering without the preview and the cache: what is kept.
fn plain<'a>(cx: &Rcx<'a>) -> Rcx<'a> {
    Rcx {
        preview: None,
        fx: cx.fx,
        size: cx.size,
        cache: None,
        span: cx.span.clone(),
        fringe: cx.fringe,
    }
}

/// What is kept above a level: one image when every layer is Normal,
/// otherwise a map of the backdrop.
/// Run `f` on each strip of a whole tile with that strip's context (no
/// preview, no cache), sharing `plain`'s fringe maps or this tile's own:
/// whole-tile composites made in strips keep their buffers in the caches,
/// as `Document::composite_tile` does.
fn in_strips(plain: &Rcx<'_>, mut f: impl FnMut(std::ops::Range<usize>, &Rcx<'_>)) {
    let own = super::FringeMemo::default();
    for start in (0..TILE * TILE).step_by(super::STRIP) {
        let span = start..start + super::STRIP;
        f(
            span.clone(),
            &Rcx {
                preview: None,
                fx: plain.fx,
                size: plain.size,
                cache: None,
                span,
                fringe: Some(plain.fringe.unwrap_or(&own)),
            },
        );
    }
}

#[cfg(test)]
thread_local! {
    static ABOVE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn make_above(lv: &Level, kept: &[Layer], key: TileKey, plain: &Rcx<'_>) -> Above {
    #[cfg(test)]
    ABOVE_BUILDS.set(ABOVE_BUILDS.get() + 1);
    // Most of a sparse layer can be empty. Avoid building a full image or
    // ten-coefficient map just to discover that it is the identity.
    if !kept
        .iter()
        .any(|l| l.props.visible && touches(l, key, plain))
    {
        return Above::Nothing;
    }
    if lv.flat {
        let mut t = vec![[0.0f32; 4]; TILE * TILE];
        in_strips(plain, |span, cx| render_layers(kept, key, &mut t[span], cx));
        return match t.iter().any(|p| p[3] > 0.0) {
            true => Above::Over(t.into()),
            false => Above::Nothing,
        };
    }
    let mut m = vec![IDENTITY; TILE * TILE];
    in_strips(plain, |span, cx| map_layers(kept, key, &mut m[span], cx));
    match m.iter().any(|p| *p != IDENTITY) {
        true => {
            let fits = map_fits(&m);
            Above::Map(m.into(), fits)
        }
        false => Above::Nothing,
    }
}

/// The live range of `siblings` around index `j` (a clipping layer
/// composites with its base; a base with the clipping layers above it).
fn live_range(siblings: &[Layer], j: usize) -> (usize, usize) {
    groups(siblings, 0)
        .find(|&(_, end)| j < end)
        .expect("layer in sibling list")
}

/// The groups (a layer with the clipping layers right above it) of
/// `layers` from `from` on, as `(base, end)`, as `render_layers` takes them.
/// A pass-through folder is always a group of its own
/// ([`Layer::takes_clips`]), and so is every clipping layer right above it.
pub(super) fn groups(layers: &[Layer], from: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut i = from;
    std::iter::from_fn(move || {
        if i >= layers.len() {
            return None;
        }
        let base = i;
        let mut end = i + 1;
        if layers[base].takes_clips() {
            while end < layers.len() && layers[end].props.clipping {
                end += 1;
            }
        }
        i = end;
        Some((base, end))
    })
}

fn threshold(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::HardMix
            | BlendMode::TsHardMix
            | BlendMode::DarkerColor
            | BlendMode::LighterColor
    )
}

/// Only a pass-through folder exposes its incoming backdrop to its children.
fn reads_threshold(layers: &[Layer]) -> bool {
    groups(layers, 0).any(|(b, _)| {
        let base = &layers[b];
        base.props.visible
            && base.props.opacity > 0.0
            && if base.is_folder() && base.props.pass_through {
                reads_threshold(base.children())
            } else {
                threshold(base.props.blend)
            }
    })
}

/// Blend modes whose result is linear in the premultiplied backdrop.
fn linear_mode(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::Normal
            | BlendMode::Multiply
            | BlendMode::Screen
            | BlendMode::Exclusion
            | BlendMode::HardLight
    )
}

/// The group with the base `layers[base]` changes any backdrop linearly.
fn linear_group(layers: &[Layer], base: usize) -> bool {
    let l = &layers[base];
    if !l.props.visible || l.props.opacity <= 0.0 {
        return true;
    }
    if l.is_folder() && l.props.pass_through {
        let children = l.children();
        return groups(children, 0).all(|(b, _)| linear_group(children, b));
    }
    linear_mode(l.props.blend)
}

/// Where the kept part of `siblings` above the live range ending at `e`
/// starts: after the last group that is not linear.
fn kept_from(siblings: &[Layer], e: usize) -> usize {
    groups(siblings, e)
        .filter(|&(b, _)| !linear_group(siblings, b))
        .last()
        .map_or(e, |(_, end)| end)
}

/// Lay a source pixel `s` (premultiplied) with `mode` and `opacity` onto
/// the backdrop map `m`: the arithmetic of `blend::composite` for the
/// linear modes, written as `color' = lp·color + lq·alpha + s·opacity`.
#[inline]
fn push(m: &mut Affine, mode: BlendMode, s: Px, opacity: f32) {
    let sa = s[3] * opacity;
    if s[3] <= 0.0 || sa <= 0.0 {
        return;
    }
    let u = m[9];
    let v = 1.0 - u;
    for i in 0..3 {
        let c = s[i] * opacity;
        let (lp, lq) = match mode {
            BlendMode::Multiply => (1.0 - sa + c, -c),
            BlendMode::Screen => (1.0 - c, 0.0),
            BlendMode::Exclusion => (1.0 - 2.0 * c, 0.0),
            BlendMode::HardLight => {
                if s[i] / s[3] <= 0.5 {
                    (1.0 - sa + 2.0 * c, -c)
                } else {
                    (1.0 - 2.0 * c + sa, c - sa)
                }
            }
            _ => (1.0 - sa, 0.0),
        };
        let (p, q, r) = (m[i], m[3 + i], m[6 + i]);
        m[i] = lp * p;
        m[3 + i] = lp * q + lq * u;
        m[6 + i] = lp * r + lq * v + c;
    }
    m[9] = (1.0 - sa) * u;
}

/// [`render_layers`] as a map of the backdrop: compose `layers` (all
/// linear, see [`linear_group`]) onto `map`.
fn map_layers(layers: &[Layer], key: TileKey, map: &mut [Affine], cx: &Rcx<'_>) {
    for (b, end) in groups(layers, 0) {
        let base = &layers[b];
        let clips = &layers[b + 1..end];
        if !base.props.visible || base.props.opacity <= 0.0 {
            continue;
        }
        if base.is_folder() && base.props.pass_through {
            if !touches(base, key, cx) {
                continue;
            }
            let mut inner = map.to_vec();
            map_layers(base.children(), key, &mut inner, cx);
            let opacity = base.props.opacity.clamp(0.0, 1.0);
            let mask = super::mask_tile(base, key, cx).map(|m| &m[cx.span.clone()]);
            for (i, (d, s)) in map.iter_mut().zip(&inner).enumerate() {
                let k = super::pass_through_share(opacity, mask, i);
                for c in 0..10 {
                    d[c] += (s[c] - d[c]) * k;
                }
            }
            continue;
        }
        let Some(src) = group_source(base, clips, key, cx) else {
            continue;
        };
        let (mode, op) = (base.props.blend, base.props.opacity);
        for (m, s) in map.iter_mut().zip(src.iter()) {
            push(m, mode, *s, op);
        }
    }
}

/// Apply a kept map to a backdrop pixel.
#[inline]
fn apply_map(d: &mut Px, m: &Affine) {
    let a = d[3];
    *d = [
        m[0] * d[0] + m[3] * a + m[6],
        m[1] * d[1] + m[4] * a + m[7],
        m[2] * d[2] + m[5] * a + m[8],
        m[9] * a + (1.0 - m[9]),
    ];
}

/// One level through the cache: the kept "below", the live part (which
/// reaches the next level through `render_group`), what is above it up to
/// the kept part, the kept "above".
pub(super) fn render_level(
    tile: &TileCache<'_>,
    level: usize,
    layers: &[Layer],
    key: TileKey,
    backdrop: &mut [Px],
    cx: &Rcx<'_>,
) {
    let c = tile.stroke;
    let lv = &c.levels[level];
    let (a, e) = lv.live;
    let plain = plain(cx);
    // what comes in is the same every time (everything outside the
    // stroke's chain stays as it is during the stroke)
    if a > 0 {
        let below = c.below((level, key, cx.span.clone()), || {
            let mut b = backdrop.to_vec();
            render_layers(&layers[..a], key, &mut b, &plain);
            b
        });
        match below {
            Some(below) => backdrop.copy_from_slice(&below),
            None => render_layers(&layers[..a], key, backdrop, &plain),
        }
    }
    render_layers(&layers[a..e], key, backdrop, cx);
    render_layers(&layers[e..lv.kept], key, backdrop, &plain);
    let kept = &layers[lv.kept..];
    if kept.is_empty() {
        return;
    }
    // what is above does not depend on the backdrop: made for the whole
    // tile once, each strip takes its part
    let above = tile.above[level].get_or_init(|| {
        c.above((level, key), || {
            make_above(
                lv,
                kept,
                key,
                &Rcx {
                    span: WHOLE,
                    ..plain
                },
            )
        })
    });
    let span = cx.span.clone();
    match above {
        None => {
            render_layers(kept, key, backdrop, &plain);
        }
        Some(Above::Nothing) => {}
        Some(Above::Over(above)) => {
            // Normal "over" of the premultiplied image of everything above
            for (d, s) in backdrop.iter_mut().zip(above[span].iter()) {
                if s[3] > 0.0 {
                    let inv = 1.0 - s[3];
                    *d = [
                        s[0] + d[0] * inv,
                        s[1] + d[1] * inv,
                        s[2] + d[2] * inv,
                        s[3] + d[3] * inv,
                    ];
                }
            }
        }
        Some(Above::Map(map, _)) => {
            for (d, m) in backdrop.iter_mut().zip(map[span].iter()) {
                apply_map(d, m);
            }
        }
    }
}

impl Document {
    /// Effective coverage of a raster pixel for hit testing. Effects and paper
    /// use the same source tile as display, including their order and mask.
    pub fn raster_covers(&self, layer: &Layer, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return false;
        }
        let mut pixel = layer.pixel(x, y);
        if pixel[3] <= 0.0 {
            return false;
        }
        if layer.props.fringe.is_none() && layer.props.paper.is_none() {
            if let Some(binary) = &layer.props.binary {
                crate::layer_fx::apply_binary(std::slice::from_mut(&mut pixel), binary.threshold);
            }
            return pixel[3] > 0.0 && layer.active_mask().is_none_or(|m| m.value(x, y) < 1.0);
        }
        let key = crate::tile::tile_key(x, y);
        let context = Rcx {
            preview: None,
            fx: self.paper_fx(),
            size: (self.width as i32, self.height as i32),
            cache: None,
            span: 0..TILE * TILE,
            fringe: None,
        };
        let index = y.rem_euclid(TILE as i32) as usize * TILE + x.rem_euclid(TILE as i32) as usize;
        super::layer_source(layer, key, &context).is_some_and(|tile| tile[index][3] > 0.0)
    }

    /// Prepare to show strokes on `layer` quickly (see [`StrokeCache`]).
    /// `None` when the layer is not in the document.
    pub fn stroke_cache(&self, layer: LayerId) -> Option<StrokeCache> {
        let path = self.path_of(layer)?;
        let mut levels = Vec::with_capacity(path.len());
        let mut threshold_above = false;
        let mut siblings: &[Layer] = &self.layers;
        for &j in &path {
            let live = live_range(siblings, j);
            // The group's base blends after its clips. Higher clips can
            // read the live source before that base meets the backdrop.
            threshold_above |= reads_threshold(&siblings[live.1..])
                || (live.0 != j && threshold(siblings[live.0].props.blend))
                || siblings[j + 1..live.1]
                    .iter()
                    .any(|l| l.props.visible && l.props.opacity > 0.0 && threshold(l.props.blend))
                || (siblings[j].id != layer && threshold(siblings[j].props.blend))
                || (siblings[j].id == layer
                    && siblings[j].props.pass_through
                    && reads_threshold(siblings[j].children()));
            let kept = kept_from(siblings, live.1);
            let flat = siblings[kept..].iter().all(|l| {
                !l.props.visible
                    || (l.props.blend == BlendMode::Normal
                        && !(l.is_folder() && l.props.pass_through))
            });
            levels.push(Level {
                ptr: siblings.as_ptr() as usize,
                len: siblings.len(),
                live,
                kept,
                flat,
            });
            siblings = siblings[j].children();
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Some(StrokeCache {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            layer,
            path,
            threshold_above,
            levels,
            entries: Mutex::default(),
            budget: BUDGET,
        })
    }

    /// [`Self::composite_tile`] through a stroke cache made from this very
    /// document (levels that no longer match are composited in full).
    pub fn composite_tile_cached(
        &self,
        key: TileKey,
        preview: Option<&super::StrokePreview<'_>>,
        cache: &StrokeCache,
        buf: &mut [Px],
    ) {
        buf.fill(self.paper());
        // in strips, as `composite_tile` (the kept "below"s are per strip)
        let fringe = super::FringeMemo::default();
        let tile = (!cache.needs_plain(self)).then(|| TileCache {
            stroke: cache,
            above: vec![std::cell::OnceCell::new(); cache.levels.len()],
        });
        for start in (0..TILE * TILE).step_by(super::STRIP) {
            let span = start..start + super::STRIP;
            render_group(
                &self.layers,
                key,
                &mut buf[span.clone()],
                &Rcx {
                    preview,
                    fx: self.paper_fx(),
                    size: (self.width as i32, self.height as i32),
                    cache: tile.as_ref(),
                    span,
                    fringe: Some(&fringe),
                },
            );
        }
    }

    /// The overview box filter weights straight RGB by alpha itself.
    /// Feeding it the screen's premultiplied bytes would darken edges.
    pub(crate) fn render_tiles_rgba8_cached(
        &self,
        keys: &[TileKey],
        preview: Option<&super::StrokePreview<'_>>,
        cache: &StrokeCache,
    ) -> Vec<Vec<u8>> {
        super::par_tiles(keys, |key, buf| {
            let (w, h) = self.tile_extent(key);
            self.composite_tile_cached(key, preview, cache, buf);
            super::display::rgba8::<false>(buf, w, h)
        })
    }

    /// Tiles for the screen: premultiplied RGBA8 (what a GPU texture
    /// takes, no round trip through straight alpha), cropped to the canvas,
    /// on all cores, through `cache` when given.
    pub fn render_tiles_premul8(
        &self,
        keys: &[TileKey],
        preview: Option<&super::StrokePreview<'_>>,
        cache: Option<&StrokeCache>,
    ) -> Vec<Vec<u8>> {
        super::par_tiles(keys, |key, buf| {
            let (w, h) = self.tile_extent(key);
            if w == 0 || h == 0 {
                return Vec::new();
            }
            match cache {
                Some(c) => self.composite_tile_cached(key, preview, c, buf),
                None => self.composite_tile(key, preview, buf),
            }
            super::display::rgba8::<true>(buf, w, h)
        })
    }
}

/// A premultiplied float pixel as premultiplied RGBA8 (colors never above
/// alpha).
pub fn premultiplied_u8(p: Px) -> [u8; 4] {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let a = q(p[3]);
    [q(p[0]).min(a), q(p[1]).min(a), q(p[2]).min(a), a]
}

#[cfg(test)]
mod tests {
    use crate::{
        BlendMode, BrushParams, Color, Command, Document, Editor, Outcome, StrokeBuilder,
        StrokePoint, Target,
    };

    fn add(ed: &mut Editor, name: &str) -> u32 {
        match ed
            .apply(Command::AddLayer {
                name: Some(name.into()),
                above: None,
                parent: None,
            })
            .unwrap()
        {
            Outcome::LayerAdded { layer } => layer,
            _ => unreachable!(),
        }
    }

    fn set(
        layer: u32,
        blend: Option<BlendMode>,
        opacity: Option<f32>,
        clipping: Option<bool>,
    ) -> Command {
        Command::SetLayer {
            layer,
            name: None,
            opacity,
            visible: None,
            blend,
            clipping,
            pass_through: None,
            locks: None,
            selection_source: None,
        }
    }

    fn paint(ed: &mut Editor, layer: u32, color: [u8; 3], y: f32) {
        ed.apply(Command::Stroke {
            layer,
            brush: BrushParams {
                size: 60.0,
                color: Color(color),
                ..BrushParams::default()
            },
            points: (0..12)
                .map(|i| StrokePoint {
                    x: 20.0 + i as f32 * 25.0,
                    y: y + i as f32 * 8.0,
                    pressure: 1.0,
                    tip_angle: None,
                })
                .collect(),
            target: Target::Pixels,
            symmetry: None,
        })
        .unwrap();
    }

    /// A kept map of linear layers does to any backdrop what compositing
    /// the layers one by one does, translucent backdrops included.
    #[test]
    fn linear_map_matches_composite() {
        use super::{IDENTITY, apply_map, push};
        let mut seed = 0x2545_f491_u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        // a premultiplied pixel, sometimes transparent or opaque
        let pixel = |rnd: &mut dyn FnMut() -> f32| {
            let a = match (rnd() * 4.0) as u32 {
                0 => 0.0,
                1 => 1.0,
                _ => rnd(),
            };
            [rnd() * a, rnd() * a, rnd() * a, a]
        };
        let modes = [
            BlendMode::Normal,
            BlendMode::Multiply,
            BlendMode::Screen,
            BlendMode::Exclusion,
            BlendMode::HardLight,
        ];
        for _ in 0..20000 {
            let backdrop = pixel(&mut rnd);
            let mut map = IDENTITY;
            let mut want = backdrop;
            for _ in 0..3 {
                let mode = modes[(rnd() * modes.len() as f32) as usize % modes.len()];
                let src = pixel(&mut rnd);
                let op = if rnd() < 0.3 { 1.0 } else { rnd() };
                push(&mut map, mode, src, op);
                want = crate::blend::composite(mode, want, src, op);
            }
            let mut got = backdrop;
            apply_map(&mut got, &map);
            for c in 0..4 {
                assert!(
                    (got[c] - want[c]).abs() < 1e-5,
                    "{backdrop:?} -> {got:?}, want {want:?}"
                );
            }
        }
    }

    /// The cached composite shows the same as the full one, for a layer at
    /// the top level, a clipping layer and a layer in a folder, with the
    /// layers above flat (all Normal) or not.
    #[test]
    fn cached_composite_matches_the_full_one() {
        for (top_mode, top2_mode, pass) in [
            (BlendMode::Normal, None, false),
            (BlendMode::Multiply, None, false),
            (BlendMode::Normal, None, true),
            // not linear: composited each time, the Multiply above kept
            (BlendMode::Overlay, Some(BlendMode::Multiply), false),
            (BlendMode::HardLight, Some(BlendMode::Screen), true),
            (BlendMode::Exclusion, Some(BlendMode::Normal), false),
            (BlendMode::Screen, Some(BlendMode::Shine), true),
        ] {
            let mut ed = Editor::new(Document::new(300, 300, Some(Color::WHITE)).unwrap());
            let bottom = ed.document().layers[0].id;
            paint(&mut ed, bottom, [200, 40, 40], 40.0);
            let mul = add(&mut ed, "mul");
            paint(&mut ed, mul, [40, 200, 200], 90.0);
            ed.apply(set(mul, Some(BlendMode::Multiply), Some(0.7), None))
                .unwrap();
            let target = add(&mut ed, "target");
            paint(&mut ed, target, [20, 20, 220], 60.0);
            let clip = add(&mut ed, "clip");
            paint(&mut ed, clip, [250, 250, 0], 70.0);
            ed.apply(set(clip, Some(BlendMode::Screen), None, Some(true)))
                .unwrap();
            let inner = add(&mut ed, "inner");
            paint(&mut ed, inner, [0, 160, 0], 120.0);
            let Outcome::LayerAdded { layer: folder } = ed
                .apply(Command::GroupLayers {
                    layers: vec![inner],
                    name: None,
                })
                .unwrap()
            else {
                unreachable!()
            };
            if pass {
                ed.apply(Command::SetLayer {
                    layer: folder,
                    name: None,
                    opacity: Some(0.8),
                    visible: None,
                    blend: None,
                    clipping: None,
                    pass_through: Some(true),
                    locks: None,
                    selection_source: None,
                })
                .unwrap();
                // a multiply layer inside the pass-through folder, under
                // the stroke's layer
                let deep = add(&mut ed, "deep");
                paint(&mut ed, deep, [200, 200, 30], 30.0);
                ed.apply(set(deep, Some(BlendMode::Multiply), None, None))
                    .unwrap();
                ed.apply(Command::MoveLayer {
                    layer: deep,
                    parent: Some(folder),
                    index: 0,
                })
                .unwrap();
            }
            let top = add(&mut ed, "top");
            paint(&mut ed, top, [90, 0, 90], 150.0);
            ed.apply(set(top, Some(top_mode), Some(0.5), None)).unwrap();
            let mut strokes = vec![target, clip, inner, bottom, top];
            if let Some(mode) = top2_mode {
                let top2 = add(&mut ed, "top2");
                paint(&mut ed, top2, [230, 120, 10], 20.0);
                ed.apply(set(top2, Some(mode), Some(0.8), None)).unwrap();
                strokes.push(top2);
            }
            let doc = ed.document();
            for layer in strokes {
                let mut b = StrokeBuilder::for_document(
                    BrushParams {
                        size: 40.0,
                        color: Color([255, 128, 0]),
                        ..BrushParams::default()
                    },
                    doc,
                )
                .unwrap();
                let l = doc.layer(layer).unwrap();
                for i in 0..10 {
                    b.push(
                        l,
                        StrokePoint {
                            x: 250.0 - i as f32 * 20.0,
                            y: 30.0 + i as f32 * 20.0,
                            pressure: 1.0,
                            tip_angle: None,
                        },
                    )
                    .unwrap();
                }
                let preview = b.preview(layer);
                let cache = doc.stroke_cache(layer).unwrap();
                // nothing kept (over the memory budget): composited each time
                let mut uncached = doc.stroke_cache(layer).unwrap();
                uncached.budget = 0;
                let mut full = vec![[0.0; 4]; crate::TILE * crate::TILE];
                let mut fast = full.clone();
                for key in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    doc.composite_tile(key, Some(&preview), &mut full);
                    // twice: the second time from the cache
                    for c in [&cache, &cache, &uncached] {
                        doc.composite_tile_cached(key, Some(&preview), c, &mut fast);
                        let worst = full
                            .iter()
                            .zip(&fast)
                            .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                            .fold(0.0f32, f32::max);
                        assert!(worst < 1e-5, "layer {layer} tile {key:?}: {worst}");
                    }
                }
            }
        }
    }

    #[test]
    fn oversized_above_is_built_once_per_tile_render() {
        let mut doc = Document::new(256, 256, None).unwrap();
        let active = doc.layers[0].id;
        let mut upper = crate::Layer::new(active + 1, "upper");
        upper
            .tiles
            .insert((0, 0), crate::tile::Tile::filled([0.5; 4]));
        doc.layers.push(upper);
        let mut cache = doc.stroke_cache(active).unwrap();
        cache.budget = 1;
        let mut expected = vec![[0.0; 4]; super::WHOLE.len()];
        let mut actual = expected.clone();
        doc.composite_tile((0, 0), None, &mut expected);
        for _ in 0..2 {
            super::ABOVE_BUILDS.set(0);
            doc.composite_tile_cached((0, 0), None, &cache, &mut actual);
            assert_eq!(actual, expected);
            assert_eq!(super::ABOVE_BUILDS.get(), 1);
        }
    }

    #[test]
    fn cache_rejects_entry_larger_than_remaining_budget() {
        let mut doc = Document::new(1, 1, None).unwrap();
        let active = doc.layers[0].id;
        let mut upper = crate::Layer::new(active + 1, "map");
        upper.props.blend = BlendMode::Multiply;
        upper
            .tiles
            .insert((0, 0), crate::tile::Tile::filled([1.0; 4]));
        doc.layers.push(upper);
        let mut cache = doc.stroke_cache(active).unwrap();
        cache.budget = 1 << 20;
        let mut buf = vec![[0.0; 4]; crate::TILE * crate::TILE];
        doc.composite_tile_cached((0, 0), None, &cache, &mut buf);
        let used = cache.entries().bytes;
        assert!(
            used <= cache.budget,
            "retained {used} bytes, budget {}",
            cache.budget
        );
    }

    #[test]
    fn concurrent_misses_share_one_entry_and_one_budget() {
        use std::sync::{Arc, Barrier};
        let doc = Document::new(1, 1, None).unwrap();
        let mut cache = doc.stroke_cache(doc.layers[0].id).unwrap();
        let bytes = std::mem::size_of::<crate::tile::Px>();
        cache.budget = bytes;
        let at = (0, (0, 0));
        let below_at = || (0, (0, 0), super::WHOLE);
        let ready = Barrier::new(2);
        std::thread::scope(|s| {
            let get = || {
                cache
                    .below(below_at(), || {
                        ready.wait();
                        vec![[1.0; 4]]
                    })
                    .unwrap()
            };
            let other = s.spawn(get);
            assert!(Arc::ptr_eq(&get(), &other.join().unwrap()));
        });
        assert_eq!(cache.entries().bytes, bytes);
        assert!(
            cache
                .above(at, || super::Above::Over(vec![[1.0; 4]].into()))
                .is_none()
        );
        assert!(
            cache
                .below(below_at(), || panic!("already resident"))
                .is_some()
        );
    }

    #[test]
    fn above_and_below_compete_for_the_last_bytes() {
        let doc = Document::new(1, 1, None).unwrap();
        let mut cache = doc.stroke_cache(doc.layers[0].id).unwrap();
        cache.budget = std::mem::size_of::<crate::tile::Px>();
        let ready = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            let below = s.spawn(|| {
                cache.below((0, (0, 0), super::WHOLE), || {
                    ready.wait();
                    vec![[1.0; 4]]
                })
            });
            let above = cache.above((0, (0, 0)), || {
                ready.wait();
                super::Above::Over(vec![[1.0; 4]].into())
            });
            assert_ne!(below.join().unwrap().is_some(), above.is_some());
        });
        assert_eq!(cache.entries().bytes, cache.budget);
    }
}
