//! The canvas view: zoom/pan transform and per-tile GPU textures.

use std::collections::{HashMap, HashSet};

use eframe::egui::{
    self, Color32, ColorImage, Pos2, Rect, TextureFilter, TextureHandle, TextureOptions, Vec2,
    pos2, vec2,
};
use sumi_core::tile::{TILE, TileKey};
use sumi_core::{Dirty, Document, Editor, StrokePreview};

pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 64.0;

/// At reduced zoom, larger visible grids use one box-filtered display image.
const FULL_VIEW_TILES: usize = 256;

/// Maps canvas pixels to screen points: scale by `zoom`, mirror
/// (horizontally, SAI's "H"), rotate by `angle`, then shift by `offset`.
/// Only the view changes; the picture does not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Screen points per canvas pixel.
    pub zoom: f32,
    /// Screen position of canvas pixel (0, 0), relative to the canvas area.
    pub offset: Vec2,
    /// View rotation in radians, clockwise on screen.
    pub angle: f32,
    /// Mirrored left to right.
    pub mirror: bool,
}

impl Default for View {
    fn default() -> Self {
        View {
            zoom: 1.0,
            offset: Vec2::ZERO,
            angle: 0.0,
            mirror: false,
        }
    }
}

impl View {
    /// Canvas vector → screen vector (no offset).
    fn forward(self, v: Vec2) -> Vec2 {
        let v = v * self.zoom;
        let v = if self.mirror { vec2(-v.x, v.y) } else { v };
        let (sin, cos) = self.angle.sin_cos();
        vec2(v.x * cos - v.y * sin, v.x * sin + v.y * cos)
    }

    /// Screen vector → canvas vector.
    fn backward(self, v: Vec2) -> Vec2 {
        let (sin, cos) = self.angle.sin_cos();
        let v = vec2(v.x * cos + v.y * sin, -v.x * sin + v.y * cos);
        let v = if self.mirror { vec2(-v.x, v.y) } else { v };
        v / self.zoom
    }

    pub fn to_screen(self, area: Rect, p: Pos2) -> Pos2 {
        area.min + self.offset + self.forward(p.to_vec2())
    }

    pub fn to_canvas(self, area: Rect, s: Pos2) -> Pos2 {
        self.backward(s - area.min - self.offset).to_pos2()
    }

    /// Whether the view is turned or mirrored (canvas edges are not screen
    /// axes).
    pub fn is_turned(self) -> bool {
        self.angle != 0.0 || self.mirror
    }

    /// The rotation as shown to the user, within ±180°. One step to the left
    /// of upright reads −15°, not 345°, which the angle slider cannot show.
    pub fn degrees(self) -> f32 {
        let deg = self.angle.to_degrees();
        let deg = if (-180.0..=180.0).contains(&deg) {
            deg
        } else {
            (deg + 180.0).rem_euclid(360.0) - 180.0
        };
        // no "-0.0°"
        if deg.abs() < 0.05 { 0.0 } else { deg }
    }

    /// Show the whole canvas centered, never magnified past 100%.
    pub fn fit(&mut self, area: Rect, width: u32, height: u32) {
        self.fit_with_margin(area, width, height, 32.0);
    }

    pub fn fit_with_margin(&mut self, area: Rect, width: u32, height: u32, margin: f32) {
        // the turned canvas's bounding box must fit
        let (sin, cos) = self.angle.sin_cos();
        let (w, h) = (width as f32, height as f32);
        let bw = w * cos.abs() + h * sin.abs();
        let bh = w * sin.abs() + h * cos.abs();
        let zx = (area.width() - margin * 2.0) / bw;
        let zy = (area.height() - margin * 2.0) / bh;
        // A long canvas can fit below the manual zoom slider's minimum.
        self.zoom = zx.min(zy).clamp(1.0 / width.max(height).max(1) as f32, 1.0);
        self.center_on(area, pos2(w * 0.5, h * 0.5));
    }

    /// Put canvas point `p` in the middle of `area`.
    pub fn center_on(&mut self, area: Rect, p: Pos2) {
        self.offset = area.size() * 0.5 - self.forward(p.to_vec2());
    }

    /// Zoom by `factor`, keeping the canvas point under `screen` in place.
    pub fn zoom_at(&mut self, area: Rect, screen: Pos2, factor: f32) {
        // Idle wheel input in a reference view must preserve a sub-2% fit.
        if factor == 1.0 {
            return;
        }
        let anchor = self.to_canvas(area, screen);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.offset = screen - area.min - self.forward(anchor.to_vec2());
    }

    /// Rotate the view by `delta` radians around the screen point `screen`.
    pub fn rotate_at(&mut self, area: Rect, screen: Pos2, delta: f32) {
        let anchor = self.to_canvas(area, screen);
        self.angle = (self.angle + delta).rem_euclid(std::f32::consts::TAU);
        if (self.angle - std::f32::consts::TAU).abs() < 1e-4 || self.angle.abs() < 1e-4 {
            self.angle = 0.0;
        }
        self.offset = screen - area.min - self.forward(anchor.to_vec2());
    }

    /// Set the rotation (radians), keeping the middle of `area` in place.
    pub fn set_angle(&mut self, area: Rect, angle: f32) {
        let mid = self.to_canvas(area, area.center());
        self.angle = angle;
        self.center_on(area, mid);
    }

    /// Mirror the view left to right, keeping the middle of `area` in place.
    pub fn toggle_mirror(&mut self, area: Rect) {
        let mid = self.to_canvas(area, area.center());
        self.mirror = !self.mirror;
        self.center_on(area, mid);
    }

    /// Set an absolute zoom, keeping the center of `area` in place.
    pub fn set_zoom(&mut self, area: Rect, zoom: f32) {
        let factor = zoom / self.zoom;
        self.zoom_at(area, area.center(), factor);
    }
}

/// Nearest-neighbour when zoomed in (crisp pixels), linear when zoomed out.
pub(crate) const TILE_TEXTURE: TextureOptions = TextureOptions {
    magnification: TextureFilter::Nearest,
    ..TextureOptions::LINEAR
};

/// Canvas pixels under a viewport. The inverse bounds also cover a turned or
/// mirrored canvas. The right and bottom edges are exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ViewRegion {
    bounds: [u32; 4],
    /// Physical display pixels along the longest axis of the clipped image.
    side: u32,
}

impl ViewRegion {
    pub(crate) fn new(doc: &Document, area: Rect, view: &View, pixels_per_point: f32) -> Self {
        Self::clipped(doc, area, area, view, pixels_per_point)
    }

    pub(crate) fn clipped(
        doc: &Document,
        area: Rect,
        clip: Rect,
        view: &View,
        pixels_per_point: f32,
    ) -> Self {
        let clip = area.intersect(clip);
        if !clip.is_positive() {
            return Self {
                bounds: [0; 4],
                side: 0,
            };
        }
        let visible = Rect::from_points(
            &[
                clip.left_top(),
                clip.right_top(),
                clip.right_bottom(),
                clip.left_bottom(),
            ]
            .map(|p| view.to_canvas(area, p)),
        );
        let bounds = [
            (visible.min.x.floor() as u32).min(doc.width),
            (visible.min.y.floor() as u32).min(doc.height),
            (visible.max.x.ceil() as u32).min(doc.width),
            (visible.max.y.ceil() as u32).min(doc.height),
        ];
        let [x0, y0, x1, y1] = bounds;
        let side = ((x1 - x0).max(y1 - y0) as f32 * view.zoom * pixels_per_point).ceil() as u32;
        Self { bounds, side }
    }

    fn tile_keys(self) -> impl Iterator<Item = TileKey> {
        let (xs, ys) = self.tiles();
        ys.flat_map(move |y| xs.clone().map(move |x| (x, y)))
    }

    fn uses_overview(self) -> bool {
        let (xs, ys) = self.tiles();
        self.reduce_main(xs.len() * ys.len())
    }

    fn tiles(self) -> (std::ops::Range<i32>, std::ops::Range<i32>) {
        let [x0, y0, x1, y1] = self.bounds;
        if x1 <= x0 || y1 <= y0 {
            return (0..0, 0..0);
        }
        let tile = TILE as u32;
        (
            (x0 / tile) as i32..x1.div_ceil(tile) as i32,
            (y0 / tile) as i32..y1.div_ceil(tile) as i32,
        )
    }

    fn reduce_main(self, tile_count: usize) -> bool {
        let [x0, y0, x1, y1] = self.bounds;
        tile_count > FULL_VIEW_TILES && self.side < (x1 - x0).max(y1 - y0)
    }

    fn reduced_side(self, slot: Option<egui::ViewportId>) -> u32 {
        match slot {
            None => self.side.clamp(1, 384),
            Some(id) if id != egui::ViewportId::ROOT => self.side.clamp(1, 1024),
            _ => {
                // Respect the physical viewport up to 4096 pixels on the long
                // axis and 4 Mi pixels in total, including non-square windows.
                let [x0, y0, x1, y1] = self.bounds;
                let (w, h) = (u64::from(x1 - x0), u64::from(y1 - y0));
                let (short, long) = (w.min(h), w.max(h).max(1));
                let mut low = 1u32;
                let mut high = self.side.clamp(1, 4096);
                while low < high {
                    let mid = low + (high - low).div_ceil(2);
                    let other = (u64::from(mid) * short).div_ceil(long).max(1);
                    if u64::from(mid) * other <= 4 * 1024 * 1024 {
                        low = mid;
                    } else {
                        high = mid - 1;
                    }
                }
                low
            }
        }
    }
}

struct ReducedView {
    region: ViewRegion,
    state: u64,
    /// Tiles last drawn through the stroke cache. It can round a pixel one
    /// level differently from the exact composite, so these have to be drawn
    /// again once no stroke is live. Remembering which ones they are matters:
    /// drawing the whole overview again would composite the entire canvas at
    /// every pen-up, just to settle the few tiles under the stroke. Kept apart
    /// from `dirty` because cancelling a stroke changes no document state.
    approximate: HashSet<TileKey>,
    /// Keep disjoint damage across frames while the navigator is deferred.
    dirty: HashSet<TileKey>,
    texture: TextureHandle,
}

/// The tiles drawn into an overview by these patches (canvas rectangles). All
/// tiles under a patch count, not only the damaged ones it was made for: the
/// patch is composited as a whole.
fn patch_tiles(patches: &[[u32; 4]]) -> HashSet<TileKey> {
    let t = TILE as u32;
    let mut keys = HashSet::new();
    for &[left, top, right, bottom] in patches {
        for y in top / t..bottom.div_ceil(t) {
            keys.extend((left / t..right.div_ceil(t)).map(|x| (x as i32, y as i32)));
        }
    }
    keys
}

impl ReducedView {
    fn invalidate(&mut self, keys: &HashSet<TileKey>) {
        let (xs, ys) = self.region.tiles();
        self.dirty.extend(
            keys.iter()
                .copied()
                .filter(|(x, y)| xs.contains(x) && ys.contains(y)),
        );
    }

    /// A few tightly cropped patches avoid compositing the gap between
    /// symmetric dabs. Bound the number of uploads even for a long diagonal,
    /// and keep one batch unless splitting saves at least half the area.
    fn patches(&self) -> Vec<[u32; 4]> {
        let [left, top, right, bottom] = self.region.bounds;
        let empty = [right, bottom, left, top];
        let t = TILE as u32;
        let include = |d: &mut [u32; 4], (x, y): TileKey| {
            let (x, y) = (x as u32 * t, y as u32 * t);
            d[0] = d[0].min(x.max(left));
            d[1] = d[1].min(y.max(top));
            d[2] = d[2].max((x + t).min(right));
            d[3] = d[3].max((y + t).min(bottom));
        };
        let mut all = empty;
        for &key in &self.dirty {
            include(&mut all, key);
        }
        let area = |&[x, y, r, b]: &[u32; 4]| u64::from(r - x) * u64::from(b - y);
        if self.dirty.len() > 1 && area(&all) >= 2 * (TILE * TILE * self.dirty.len()) as u64 {
            // Bucket by position, then crop each bucket to its actual damage.
            // Assign whole tiles so bucket boundaries never split a dab.
            let mut boxes = [empty; 9];
            for &(x, y) in &self.dirty {
                let col = (x as u32 * t).saturating_sub(all[0]) * 3 / (all[2] - all[0]);
                let row = (y as u32 * t).saturating_sub(all[1]) * 3 / (all[3] - all[1]);
                include(&mut boxes[(row * 3 + col) as usize], (x, y));
            }
            let parts: Vec<_> = boxes.into_iter().filter(|d| *d != empty).collect();
            if 2 * parts.iter().map(area).sum::<u64>() <= area(&all) {
                return parts;
            }
        }
        vec![all]
    }

    fn paint(&self, painter: &egui::Painter, area: Rect, view: &View) {
        let [x0, y0, x1, y1] = self.region.bounds.map(|n| n as f32);
        let corners = [pos2(x0, y0), pos2(x1, y0), pos2(x1, y1), pos2(x0, y1)]
            .map(|p| view.to_screen(area, p));
        textured_quad(painter, self.texture.id(), corners, vec2(1.0, 1.0));
    }

    #[allow(clippy::too_many_arguments)]
    fn update<K>(
        mut entry: std::collections::hash_map::Entry<'_, K, Self>,
        ctx: &egui::Context,
        doc: &Document,
        state: u64,
        preview: Option<&StrokePreview<'_>>,
        cache: Option<&sumi_core::StrokeCache>,
        region: ViewRegion,
        defer: bool,
    ) where
        K: std::hash::Hash + Eq,
    {
        let [x0, y0, x1, y1] = region.bounds;
        if x0 >= x1 || y0 >= y1 {
            if let std::collections::hash_map::Entry::Occupied(image) = entry {
                image.remove();
            }
            return;
        }
        let mut cached = match &mut entry {
            std::collections::hash_map::Entry::Occupied(e) => Some(e.get_mut()),
            std::collections::hash_map::Entry::Vacant(_) => None,
        };
        if cache.is_none()
            && let Some(image) = cached.as_deref_mut()
        {
            let settle = std::mem::take(&mut image.approximate);
            image.dirty.extend(settle);
        }
        let reusable = cached
            .as_ref()
            .filter(|image| image.region == region && image.state == state);
        if reusable.is_some_and(|image| image.dirty.is_empty())
            || (defer && cached.as_ref().is_some_and(|image| image.region == region))
        {
            return;
        }
        // Adjacent patches may share an output bin. Both compute its whole
        // footprint on the full region's grid, so either write is identical.
        let render = |damage| {
            let part = sumi_core::io::preview_region_patch(
                doc,
                region.bounds,
                region.side,
                preview,
                cache,
                damage,
            )
            .ok()?;
            let size = [part.width as usize, part.height as usize];
            Some((
                part.origin,
                ColorImage::from_rgba_unmultiplied(size, &part.rgba),
            ))
        };
        let patches = reusable.map_or_else(|| vec![region.bounds], |image| image.patches());
        let approximate = match cache {
            Some(_) => patch_tiles(&patches),
            None => HashSet::new(),
        };
        let Some(cached) = cached else {
            if let Some((_, image)) = render(region.bounds) {
                entry.or_insert_with(|| ReducedView {
                    region,
                    state,
                    approximate,
                    dirty: HashSet::new(),
                    texture: ctx.load_texture("canvas overview", image, TILE_TEXTURE),
                });
            }
            return;
        };
        for damage in patches {
            let Some((origin, image)) = render(damage) else {
                if let std::collections::hash_map::Entry::Occupied(image) = entry {
                    image.remove();
                }
                return;
            };
            if damage != region.bounds || cached.texture.size() == image.size {
                // A pan can change every sample without changing texture size.
                cached.texture.set_partial(origin, image, TILE_TEXTURE);
            } else {
                cached.texture.set(image, TILE_TEXTURE);
            }
        }
        cached.region = region;
        cached.state = state;
        cached.dirty.clear();
        // (After a change of region or size these can name tiles outside it;
        // `patches` would then start from the wrong box.)
        cached.approximate.extend(approximate);
        let (xs, ys) = cached.region.tiles();
        cached
            .approximate
            .retain(|(x, y)| xs.contains(x) && ys.contains(y));
    }
}

/// One texture per 256×256 tile of the flattened picture, so a stroke only
/// re-uploads the tiles it touches.
#[derive(Default)]
pub struct TileTextures {
    textures: HashMap<TileKey, TextureHandle>,
    checker: [std::sync::OnceLock<TextureHandle>; 2],
    /// While a stroke is drawn (or pixels are moved, transformed, or a
    /// gradient is previewed on one layer): what lies below and above that
    /// layer, composited once (see `sumi_core::StrokeCache`), for the
    /// document state it was made in.
    /// (Shared with the GPU display, which shows the same previews.)
    stroke_cache: Option<(u64, std::sync::Arc<sumi_core::StrokeCache>)>,
    /// The last change of only a layer's opacity or blend mode, as (layer,
    /// merge key): a second one in a row is a drag on the slider.
    props_change: Option<(sumi_core::LayerId, u64)>,
    /// Tiles composited through kept composites (for the self-test).
    pub(crate) cached_uploads: usize,
    /// Tiles composited and uploaded (for the self-test).
    pub(crate) uploads: usize,
    // Pixel capture is populated only in the isolated self-test process.
    pub(crate) pixels: HashMap<TileKey, Vec<u8>>,
    pending: HashSet<TileKey>,
    full_region: Option<ViewRegion>,
    restored_regions: Vec<ViewRegion>,
    restored_images: HashMap<ViewRegion, ReducedView>,
    main_region: Option<ViewRegion>,
    /// One bounded image for the navigator (None) and each zoomed-out view.
    reduced: HashMap<Option<egui::ViewportId>, ReducedView>,
    pub(crate) defer_navigator: bool,
    /// Source of the last move, transform or gradient. A layer switch can
    /// precede removal of its preview from the display.
    pub(crate) preview_layer: Option<sumi_core::LayerId>,
}

impl TileTextures {
    /// Invalidate the CPU cache and return the same damage for the GPU, if
    /// this document is on the main canvas.
    pub(crate) fn invalidate_document(
        &mut self,
        editor: &mut Editor,
        stale: &mut HashSet<TileKey>,
    ) -> Dirty {
        let mut dirty = editor.take_dirty();
        if !stale.is_empty() {
            let restored = self.take_stale_damage(editor.document(), stale);
            match &mut dirty {
                Dirty::All => {}
                Dirty::Tiles(keys) => keys.extend(restored),
                Dirty::Nothing => dirty = Dirty::Tiles(restored),
            }
        }
        if !matches!(dirty, Dirty::All) {
            // take_dirty covers every change since the last sync, including
            // undo, so with that damage noted the images belong to the new
            // state. `Nothing` counts too: a new selection is a new state with
            // the same picture. (`All` drops the images in `invalidate`.)
            for image in self
                .reduced
                .values_mut()
                .chain(self.restored_images.values_mut())
            {
                image.state = editor.state_id();
            }
        }
        self.invalidate(&dirty);
        dirty
    }

    pub(crate) fn take_stale_damage(
        &mut self,
        doc: &Document,
        stale: &mut HashSet<TileKey>,
    ) -> HashSet<TileKey> {
        let keys = std::mem::take(stale);
        match self.preview_layer.take() {
            Some(layer) => doc.composite_damage(layer, keys.into_iter()),
            None => keys,
        }
    }

    pub fn clear(&mut self) {
        self.textures.clear();
        self.pixels.clear();
        self.pending.clear();
        self.full_region = None;
        self.main_region = None;
        self.restored_regions.clear();
        self.restored_images.clear();
        self.reduced.clear();
        self.end_stroke();
    }

    pub(crate) fn invalidate(&mut self, dirty: &sumi_core::command::Dirty) {
        match dirty {
            sumi_core::command::Dirty::All => self.clear(),
            sumi_core::command::Dirty::Tiles(keys) => {
                self.invalidate_reduced(keys);
                self.pending.extend(keys);
            }
            sumi_core::command::Dirty::Nothing => {}
        }
    }

    fn invalidate_reduced(&mut self, keys: &HashSet<TileKey>) {
        for image in self
            .reduced
            .values_mut()
            .chain(self.restored_images.values_mut())
        {
            image.invalidate(keys);
        }
    }

    /// Reuse sumi's alpha-weighted region renderer so marks outside the main
    /// viewport also reach the navigator. Cache by physical size and damage.
    pub(crate) fn ensure_reduced(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        state: u64,
        preview: Option<&StrokePreview<'_>>,
        mut region: ViewRegion,
        slot: Option<egui::ViewportId>,
    ) {
        region.side = region.reduced_side(slot);
        let cache = preview.and_then(|p| self.shared_cache(doc, state, p.layer));
        ReducedView::update(
            self.reduced.entry(slot),
            ctx,
            doc,
            state,
            preview,
            cache.as_deref(),
            region,
            slot.is_none() && self.defer_navigator,
        );
    }

    pub(crate) fn forget_view(&mut self, viewport: egui::ViewportId) {
        self.reduced.remove(&Some(viewport));
    }

    /// The GPU borrows CPU textures for live strokes. Limit those direct
    /// uploads even on frames where the main view never calls ensure.
    pub(crate) fn track_main_region(&mut self, region: ViewRegion) {
        if self.main_region == Some(region) && self.restored_regions.is_empty() {
            return;
        }
        self.restored_regions.clear();
        self.restored_images.clear();
        self.main_region = Some(region);
        let (xs, ys) = region.tiles();
        let tiled = !region.reduce_main(xs.len() * ys.len());
        if tiled
            && self
                .full_region
                .is_some_and(|r| r.tiles() == (xs.clone(), ys.clone()))
        {
            // A sub-tile pan or zoom changes the screen transform only.
            return;
        }
        let visible = |&(x, y): &TileKey| tiled && xs.contains(&x) && ys.contains(&y);
        self.textures.retain(|k, _| visible(k));
        self.pixels.retain(|k, _| visible(k));
        self.full_region = None;
    }

    pub(crate) fn track_main_views(&mut self, region: ViewRegion, extra: &[ViewRegion]) {
        if extra.is_empty() {
            self.track_main_region(region);
        } else {
            // Restored views share the full-resolution textures. Their combined
            // pass below evicts keys; live stroke uploads still use the active view.
            self.main_region = Some(region);
        }
    }

    pub(crate) fn ensure_views(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        state: u64,
        preview: Option<&StrokePreview<'_>>,
        region: ViewRegion,
        extra: &[ViewRegion],
    ) -> usize {
        if extra.is_empty() {
            if ctx.viewport_id() == egui::ViewportId::ROOT && !self.restored_regions.is_empty() {
                self.restored_regions.clear();
                self.restored_images.clear();
            }
            return self.ensure(ctx, doc, state, preview, region);
        }
        let regions = || std::iter::once(region).chain(extra.iter().copied());
        let changed = self.restored_regions.iter().copied().ne(regions());
        if changed {
            self.restored_regions.clear();
            self.restored_regions.extend(regions());
            self.restored_images
                .retain(|r, _| self.restored_regions.contains(r));
            self.reduced.remove(&Some(egui::ViewportId::ROOT));
            ctx.request_repaint();
        }
        for r in regions().filter(|r| r.uses_overview()) {
            let overview = ViewRegion {
                side: r.reduced_side(Some(egui::ViewportId::ROOT)),
                ..r
            };
            let cache = preview.and_then(|p| self.shared_cache(doc, state, p.layer));
            ReducedView::update(
                self.restored_images.entry(r),
                ctx,
                doc,
                state,
                preview,
                cache.as_deref(),
                overview,
                false,
            );
        }
        if !changed && self.pending.is_empty() && self.full_region.is_none() {
            return 0;
        }
        self.full_region = None;
        let visible: HashSet<_> = regions()
            .filter(|r| !r.uses_overview())
            .flat_map(ViewRegion::tile_keys)
            .collect();
        self.textures.retain(|k, _| visible.contains(k));
        self.pixels.retain(|k, _| visible.contains(k));
        self.ensure_tiles(ctx, doc, state, preview, visible.into_iter())
    }

    /// Materialize the clipped view. When a zoomed-out main view spans too
    /// many tiles, keep a display-sized image of the entire visible region.
    pub(crate) fn ensure(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        state: u64,
        preview: Option<&StrokePreview<'_>>,
        region: ViewRegion,
    ) -> usize {
        let (xs, ys) = region.tiles();
        let slot = Some(ctx.viewport_id());
        let [x0, y0, x1, y1] = region.bounds;
        let reference = ctx.viewport_id() != egui::ViewportId::ROOT;
        // A tiny canvas that fits unscaled shares its regular textures.
        let fits_unscaled = region.bounds == [0, 0, doc.width, doc.height]
            && doc.width.max(doc.height) <= region.side.min(1024);
        if region.reduce_main(xs.len() * ys.len()) || (reference && !fits_unscaled) {
            if !reference {
                self.textures.clear();
                self.pixels.clear();
                self.full_region = None;
                self.pending.clear();
            }
            self.ensure_reduced(ctx, doc, state, preview, region, slot);
            return 0;
        }
        self.reduced.remove(&slot);
        if self.pending.is_empty()
            && self
                .full_region
                .is_some_and(|r| r == region || r.tiles() == (xs.clone(), ys.clone()))
        {
            self.full_region = Some(region);
            return 0;
        }
        let visible = |&(x, y): &TileKey| xs.contains(&x) && ys.contains(&y);
        self.textures.retain(|k, _| visible(k));
        self.pixels.retain(|k, _| visible(k));
        let count = self.ensure_tiles(ctx, doc, state, preview, region.tile_keys());
        self.full_region = (x0 < x1 && y0 < y1).then_some(region);
        count
    }

    fn ensure_tiles(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        state: u64,
        preview: Option<&StrokePreview<'_>>,
        visible: impl Iterator<Item = TileKey>,
    ) -> usize {
        let (nx, ny) = doc.tile_grid();
        let sparse = nx * ny > 64;
        let mut keys = Vec::new();
        for key in visible {
            if self.textures.contains_key(&key) && !self.pending.contains(&key) {
                continue;
            }
            if sparse && !doc.tile_has_content(key, preview) {
                self.textures.remove(&key);
                self.pixels.remove(&key);
            } else {
                keys.push(key);
            }
        }
        let cache = if let Some(preview) = preview.filter(|_| !keys.is_empty()) {
            self.shared_cache(doc, state, preview.layer)
        } else {
            self.stroke_cache
                .as_ref()
                .filter(|(s, _)| *s == state)
                .map(|(_, c)| c.clone())
        };
        // 64 tiles a batch keep every worker busy (16 MiB of RGBA8)
        for batch in keys.chunks(64) {
            self.upload(ctx, doc, batch.iter().copied(), preview, cache.as_deref());
        }
        self.pending.clear();
        keys.len()
    }

    #[cfg(test)]
    pub(crate) fn ensure_whole_fixture(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        state: u64,
        preview: Option<&StrokePreview<'_>>,
    ) -> usize {
        self.ensure(
            ctx,
            doc,
            state,
            preview,
            ViewRegion {
                bounds: [0, 0, doc.width, doc.height],
                side: doc.width.max(doc.height),
            },
        )
    }

    /// The most recently requested tile region is ready and has no pending edits.
    pub(crate) fn is_current(&self) -> bool {
        // Auto backend selection still requires the exact requested view.
        self.full_region
            .is_some_and(|r| self.main_region.is_none_or(|main| main == r))
            && self.pending.is_empty()
    }

    /// A tile's texture (the GPU display borrows CPU stroke tiles).
    pub(crate) fn texture(&self, key: &TileKey) -> Option<&TextureHandle> {
        self.textures.get(key)
    }

    /// Inspect the texture update sent to egui without creating a window.
    #[cfg(test)]
    pub(crate) fn uploaded_first_pixel(
        &self,
        ctx: &egui::Context,
        key: TileKey,
    ) -> Option<Color32> {
        let id = self.texture(&key)?.id();
        let updates = ctx.tex_manager().write().take_delta();
        let delta = updates.set.get(&id)?.last()?;
        let egui::ImageData::Color(image) = &delta.image;
        image.pixels.first().copied()
    }

    /// Exchange only the overlay tiles. Restoring a dialog then needs no
    /// pixel computation, including tiles which lacked a cached texture.
    pub(crate) fn swap_preview(&mut self, other: &mut Self, keys: &HashSet<TileKey>) {
        fn swap<T>(a: &mut HashMap<TileKey, T>, b: &mut HashMap<TileKey, T>, k: TileKey) {
            let old = a.remove(&k);
            if let Some(v) = b.remove(&k) {
                a.insert(k, v);
            }
            if let Some(v) = old {
                b.insert(k, v);
            }
        }
        self.invalidate_reduced(keys);
        other.invalidate_reduced(keys);
        for &k in keys {
            swap(&mut self.textures, &mut other.textures, k);
            swap(&mut self.pixels, &mut other.pixels, k);
            let pending = self.pending.remove(&k);
            if other.pending.remove(&k) || !self.textures.contains_key(&k) {
                self.pending.insert(k);
            }
            if pending {
                other.pending.insert(k);
            }
        }
    }

    pub fn refresh(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        keys: impl IntoIterator<Item = TileKey>,
        preview: Option<&StrokePreview<'_>>,
    ) {
        self.upload(ctx, doc, keys, preview, None);
    }

    /// [`Self::refresh`] for a stroke in progress on `preview.layer`, with
    /// the layers below and above it kept from frame to frame while the
    /// document (`state`) stays the same.
    pub fn refresh_stroke(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        state: u64,
        keys: HashSet<TileKey>,
        preview: &StrokePreview<'_>,
    ) {
        self.invalidate_reduced(&keys);
        self.pending.extend(&keys);
        let Some(region) = self.main_region else {
            return;
        };
        let (xs, ys) = region.tiles();
        if region.reduce_main(xs.len() * ys.len()) {
            return;
        }
        let keys: Vec<_> = keys
            .into_iter()
            .filter(|(x, y)| xs.contains(x) && ys.contains(y))
            .collect();
        if keys.is_empty() {
            return;
        }
        let cache = self.shared_cache(doc, state, preview.layer);
        // 64 tiles a batch keep every worker busy (16 MiB of RGBA8)
        for batch in keys.chunks(64) {
            self.upload(
                ctx,
                doc,
                batch.iter().copied(),
                Some(preview),
                cache.as_deref(),
            );
        }
    }

    /// The document went from state `old` to `new` by a change of only
    /// `layer`'s opacity or blend mode (applied with merge `key`): what lies
    /// below and above the layer stays the same, so composites kept for it
    /// still hold. While the slider is dragged (the same change twice in a
    /// row) start keeping them.
    pub fn layer_props_changed(
        &mut self,
        doc: &Document,
        layer: sumi_core::LayerId,
        key: u64,
        old: u64,
        new: u64,
    ) {
        let dragging = self.props_change == Some((layer, key));
        self.props_change = Some((layer, key));
        match &mut self.stroke_cache {
            Some((state, c)) if *state == old && c.layer() == layer => *state = new,
            _ if dragging => {
                self.stroke_cache = doc
                    .stroke_cache(layer)
                    .map(|c| (new, std::sync::Arc::new(c)))
            }
            _ => {}
        }
    }

    /// Some other change: the next opacity or blend change starts afresh.
    pub fn forget_props_change(&mut self) {
        self.props_change = None;
    }

    /// Kept composites made for another document state are of no use.
    pub fn drop_stale_cache(&mut self, state: u64) {
        if self.stroke_cache.as_ref().is_some_and(|(s, _)| *s != state) {
            self.stroke_cache = None;
        }
    }

    /// The layer composites are kept for (for the self-test).
    pub(crate) fn kept_for(&self) -> Option<sumi_core::LayerId> {
        self.stroke_cache.as_ref().map(|(_, c)| c.layer())
    }

    /// The composites kept for previews of `layer` in document `state`
    /// (made now if there are none), for the GPU display to use too.
    pub(crate) fn shared_cache(
        &mut self,
        doc: &Document,
        state: u64,
        layer: sumi_core::LayerId,
    ) -> Option<std::sync::Arc<sumi_core::StrokeCache>> {
        let fresh = self
            .stroke_cache
            .as_ref()
            .is_some_and(|(s, c)| *s == state && c.layer() == layer);
        if !fresh {
            self.stroke_cache = doc
                .stroke_cache(layer)
                .map(|c| (state, std::sync::Arc::new(c)));
        }
        self.stroke_cache.as_ref().map(|(_, c)| c.clone())
    }

    /// The stroke (or preview) is over: forget the kept composites.
    pub fn end_stroke(&mut self) {
        self.stroke_cache = None;
        self.props_change = None;
    }

    fn upload(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        keys: impl IntoIterator<Item = TileKey>,
        preview: Option<&StrokePreview<'_>>,
        cache: Option<&sumi_core::StrokeCache>,
    ) {
        let keys: Vec<TileKey> = keys
            .into_iter()
            .filter(|&k| {
                let (w, h) = doc.tile_extent(k);
                w > 0 && h > 0
            })
            .collect();
        // composite on all cores (premultiplied, as the texture takes it),
        // then upload one by one
        if cache.is_some() {
            self.cached_uploads += keys.len();
        }
        let rendered = doc.render_tiles_premul8(&keys, preview, cache);
        self.upload_pixels(ctx, doc, keys, rendered);
    }

    pub(crate) fn upload_pixels(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        keys: Vec<TileKey>,
        rendered: Vec<Vec<u8>>,
    ) {
        for (key, rgba) in keys.into_iter().zip(rendered) {
            self.pending.remove(&key);
            self.uploads += 1;
            let (w, h) = doc.tile_extent(key);
            let image = ColorImage::from_rgba_premultiplied([w, h], &rgba);
            if std::env::var_os("SUMI_SELFTEST").is_some() {
                self.pixels.insert(key, rgba);
            }
            match self.textures.get_mut(&key) {
                // in place: a whole new image makes the renderer allocate a
                // new texture and bind group for every tile of every frame
                Some(t) if t.size() == [w, h] => t.set_partial([0, 0], image, TILE_TEXTURE),
                Some(t) => t.set(image, TILE_TEXTURE),
                None => {
                    let t =
                        ctx.load_texture(format!("tile {},{}", key.0, key.1), image, TILE_TEXTURE);
                    self.textures.insert(key, t);
                }
            }
        }
    }

    /// Paint the canvas into `area`.
    pub fn paint(&self, painter: &egui::Painter, area: Rect, view: &View, doc: &Document) {
        if !self.restored_images.is_empty() && painter.ctx().viewport_id() == egui::ViewportId::ROOT
        {
            let region = ViewRegion::clipped(
                doc,
                area,
                painter.clip_rect(),
                view,
                painter.ctx().pixels_per_point(),
            );
            if let Some(image) = self.restored_images.get(&region) {
                self.paint_with(painter, area, view, doc, std::iter::empty());
                image.paint(painter, area, view);
                return;
            }
        }
        if self
            .reduced
            .contains_key(&Some(painter.ctx().viewport_id()))
        {
            self.paint_reduced(painter, area, view, doc, Some(painter.ctx().viewport_id()));
            return;
        }
        let tiles = self.textures.iter().map(|(k, t)| (*k, t.id()));
        self.paint_with(painter, area, view, doc, tiles);
    }

    pub(crate) fn paint_reduced(
        &self,
        painter: &egui::Painter,
        area: Rect,
        view: &View,
        doc: &Document,
        slot: Option<egui::ViewportId>,
    ) {
        self.paint_with(painter, area, view, doc, std::iter::empty());
        if let Some(image) = self.reduced.get(&slot) {
            image.paint(painter, area, view);
        }
    }

    pub(crate) fn navigator_size(&self) -> Option<[usize; 2]> {
        self.reduced.get(&None).map(|image| image.texture.size())
    }

    /// [`Self::paint`] showing other textures for the tiles (the GPU
    /// display's) over this canvas background.
    pub(crate) fn paint_with(
        &self,
        painter: &egui::Painter,
        area: Rect,
        view: &View,
        doc: &Document,
        tiles: impl Iterator<Item = (TileKey, egui::TextureId)>,
    ) {
        let (w, h) = (doc.width as f32, doc.height as f32);
        let corners = [pos2(0.0, 0.0), pos2(w, 0.0), pos2(w, h), pos2(0.0, h)]
            .map(|p| view.to_screen(area, p));
        // Drop shadow, then a checkerboard for transparent canvases.
        painter.add(egui::Shape::convex_polygon(
            corners.iter().map(|p| *p + vec2(3.0, 3.0)).collect(),
            Color32::from_black_alpha(60),
            egui::Stroke::NONE,
        ));
        if let Some(c) = doc.background {
            let [r, g, b] = c.0;
            painter.add(egui::Shape::convex_polygon(
                corners.to_vec(),
                Color32::from_rgb(r, g, b),
                egui::Stroke::NONE,
            ));
        } else {
            let background = doc.canvas_background();
            let [a, b] = background.preview_colors().map(|c| {
                let [r, g, b] = c.0;
                Color32::from_rgb(r, g, b)
            });
            if a == b || view.zoom * 16.0 < 1.0 {
                // Subpixel checker cells average to one gray in SAI's lower mip levels.
                let fill = if a == b {
                    a
                } else {
                    Color32::from_gray(((u16::from(a.r()) + u16::from(b.r())) / 2) as u8)
                };
                painter.add(egui::Shape::convex_polygon(
                    corners.to_vec(),
                    fill,
                    egui::Stroke::NONE,
                ));
            } else {
                let texture =
                    self.checker[usize::from(background.mode == 0x10)].get_or_init(|| {
                        painter.ctx().load_texture(
                            "canvas-checker",
                            ColorImage::new([2, 2], vec![a, b, b, a]),
                            TextureOptions::NEAREST_REPEAT,
                        )
                    });
                // One period covers two 16-canvas-pixel cells, including in rotated views.
                textured_quad(painter, texture.id(), corners, vec2(w / 32.0, h / 32.0));
            }
        }
        paint_ids(painter, area, view, doc, tiles);
    }

    /// Paint only content, also used by the transparent IME overlay.
    pub(crate) fn paint_tiles(
        &self,
        painter: &egui::Painter,
        area: Rect,
        view: &View,
        doc: &Document,
    ) {
        let tiles = self.textures.iter().map(|(k, t)| (*k, t.id()));
        paint_ids(painter, area, view, doc, tiles);
    }
}

fn paint_ids(
    painter: &egui::Painter,
    area: Rect,
    view: &View,
    doc: &Document,
    tiles: impl Iterator<Item = (TileKey, egui::TextureId)>,
) {
    for (key, tex) in tiles {
        let (tw, th) = doc.tile_extent(key);
        let (x0, y0) = (
            (key.0 as usize * TILE) as f32,
            (key.1 as usize * TILE) as f32,
        );
        let quad = [
            pos2(x0, y0),
            pos2(x0 + tw as f32, y0),
            pos2(x0 + tw as f32, y0 + th as f32),
            pos2(x0, y0 + th as f32),
        ]
        .map(|p| view.to_screen(area, p));
        let bounds = Rect::from_points(&quad);
        if !bounds.intersects(area) {
            continue;
        }
        if view.is_turned() {
            textured_quad(painter, tex, quad, vec2(1.0, 1.0));
        } else {
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            painter.image(tex, bounds, uv, Color32::WHITE);
        }
    }
}

fn textured_quad(painter: &egui::Painter, texture: egui::TextureId, quad: [Pos2; 4], size: Vec2) {
    let mut mesh = egui::Mesh::with_texture(texture);
    let uvs = [
        Pos2::ZERO,
        pos2(size.x, 0.0),
        size.to_pos2(),
        pos2(0.0, size.y),
    ];
    for (pos, uv) in quad.into_iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv,
            color: Color32::WHITE,
        });
    }
    mesh.indices.extend([0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shown_angle_stays_within_half_a_turn() {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(80.0, 60.0));
        let step = std::f32::consts::PI / 12.0;
        let mut v = View::default();
        v.rotate_at(area, area.center(), -step);
        assert!((v.degrees() + 15.0).abs() < 1e-3, "{}", v.degrees());
        v.rotate_at(area, area.center(), step);
        assert_eq!(v.degrees().to_bits(), 0.0f32.to_bits());
        // both ends of the angle slider stay where the user put them
        for end in [-180.0f32, 180.0] {
            v.set_angle(area, end.to_radians());
            assert_eq!(v.degrees(), end);
        }
    }

    #[test]
    fn screen_canvas_round_trip_and_zoom_anchor() {
        let area = Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0));
        let mut v = View::default();
        v.fit(area, 1600, 1200);
        let p = pos2(321.0, 654.0);
        let s = v.to_screen(area, p);
        let back = v.to_canvas(area, s);
        assert!((back - p).length() < 1e-3);
        let under = v.to_canvas(area, pos2(400.0, 300.0));
        v.zoom_at(area, pos2(400.0, 300.0), 3.0);
        assert!((v.to_canvas(area, pos2(400.0, 300.0)) - under).length() < 1e-3);
    }

    #[test]
    fn turned_views_round_trip_and_keep_their_anchor() {
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(800.0, 600.0));
        let mut v = View::default();
        v.fit(area, 1000, 700);
        v.rotate_at(area, pos2(300.0, 200.0), 0.7);
        v.toggle_mirror(area);
        let p = pos2(123.0, 456.0);
        assert!((v.to_canvas(area, v.to_screen(area, p)) - p).length() < 1e-2);
        let under = v.to_canvas(area, pos2(500.0, 400.0));
        v.zoom_at(area, pos2(500.0, 400.0), 2.0);
        assert!((v.to_canvas(area, pos2(500.0, 400.0)) - under).length() < 1e-2);
        let mid = v.to_canvas(area, area.center());
        v.set_angle(area, 0.0);
        assert!((v.to_canvas(area, area.center()) - mid).length() < 1e-2);
        // mirrored: canvas x grows to the left on screen
        let a = v.to_screen(area, pos2(0.0, 0.0));
        let b = v.to_screen(area, pos2(10.0, 0.0));
        assert!(b.x < a.x);
    }

    #[test]
    fn fit_centers_and_caps_at_100_percent() {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0));
        let mut v = View::default();
        v.fit(area, 200, 100);
        assert_eq!(v.zoom, 1.0);
        assert_eq!(v.offset, vec2(400.0, 350.0));
    }

    #[test]
    fn distant_restored_views_upload_only_visible_tiles_once() {
        let mut doc = Document::new(12_288, 12_288, None).unwrap();
        let near = ViewRegion {
            bounds: [0, 0, 512, 512],
            side: 512,
        };
        let far = ViewRegion {
            bounds: [11_776, 11_776, 12_288, 12_288],
            side: 512,
        };
        let gap = (24, 24);
        for (x, y) in near.tile_keys().chain(far.tile_keys()).chain([gap]) {
            doc.layers[0].set_pixel(x * 256, y * 256, [1., 0., 0., 1.]);
        }
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        assert_eq!(
            tiles.ensure_views(&ctx, &doc, 0, None, near, &[far, near]),
            8
        );
        assert_eq!(tiles.textures.len(), 8);
        assert!(tiles.texture(&gap).is_none());
        assert_eq!(
            tiles.ensure_views(&ctx, &doc, 0, None, near, &[far, near]),
            0
        );
        assert_eq!(tiles.ensure_views(&ctx, &doc, 0, None, near, &[]), 0);
        assert_eq!(tiles.textures.len(), 4);
    }

    #[test]
    fn restored_overviews_keep_each_windows_resolution() {
        let doc = Document::new(12_288, 12_288, None).unwrap();
        let a = ViewRegion {
            bounds: [0, 0, 4608, 4608],
            side: 32,
        };
        let b = ViewRegion {
            bounds: [7680, 7680, 12_288, 12_288],
            side: 64,
        };
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        tiles.ensure_views(&ctx, &doc, 0, None, a, &[b]);
        assert_eq!(tiles.restored_images[&a].texture.size(), [32, 32]);
        assert_eq!(tiles.restored_images[&b].texture.size(), [64, 64]);
        assert!(tiles.textures.is_empty());
        let detail = ViewRegion {
            bounds: [0, 0, 256, 256],
            side: 256,
        };
        tiles.ensure_views(&ctx, &doc, 0, None, detail, &[b]);
        assert_eq!(tiles.restored_images.len(), 1);
        assert!(tiles.restored_images.contains_key(&b));
    }

    #[test]
    fn off_canvas_damage_does_not_count_as_a_cpu_draw() {
        let doc = Document::new(16, 16, None).unwrap();
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        assert_eq!(tiles.ensure_whole_fixture(&ctx, &doc, 0, None), 1);
        tiles.invalidate(&sumi_core::command::Dirty::Tiles(HashSet::from([(1, 0)])));
        assert_eq!(tiles.ensure_whole_fixture(&ctx, &doc, 0, None), 0);
    }

    #[test]
    fn pan_and_zoom_within_one_grid_keep_textures_but_respect_damage() {
        let doc = Document::new(1024, 1024, None).unwrap();
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        let region = ViewRegion {
            bounds: [0, 0, 450, 450],
            side: 550,
        };
        tiles.track_main_region(region);
        assert_eq!(tiles.ensure(&ctx, &doc, 0, None, region), 4);
        let id = tiles.texture(&(0, 0)).unwrap().id();
        let _ = ctx.tex_manager().write().take_delta();
        for n in 1..=50 {
            let next = ViewRegion {
                bounds: [n, n, 450 + n, 450 + n],
                side: 550 + n,
            };
            tiles.track_main_region(next);
            assert!(!tiles.is_current());
            assert_eq!(tiles.ensure(&ctx, &doc, 0, None, next), 0);
            assert!(tiles.is_current());
            assert_eq!(tiles.texture(&(0, 0)).unwrap().id(), id);
        }
        assert!(ctx.tex_manager().write().take_delta().set.is_empty());
        tiles.invalidate(&Dirty::Tiles([(0, 0)].into()));
        tiles.track_main_region(region);
        assert_eq!(tiles.ensure(&ctx, &doc, 1, None, region), 1);
        let next = ViewRegion {
            bounds: [256, 0, 513, 450],
            side: 600,
        };
        tiles.track_main_region(next);
        assert_eq!(tiles.ensure(&ctx, &doc, 1, None, next), 2);
        assert!(tiles.texture(&(0, 0)).is_none());
    }

    #[test]
    fn overview_shares_the_live_cache_and_settles_on_cancel() {
        let doc = Document::new(513, 289, None).unwrap();
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        let region = ViewRegion {
            bounds: [0, 0, 513, 289],
            side: 137,
        };
        let dabs = [((1, 0), sumi_core::tile::Tile::filled([0., 0.5, 0., 0.5]))].into();
        let preview = StrokePreview {
            layer: doc.layers[0].id,
            tiles: &dabs,
            mask: &Default::default(),
        };
        tiles.ensure_reduced(&ctx, &doc, 0, Some(&preview), region, None);
        let cache = tiles.stroke_cache.as_ref().unwrap().1.id();
        tiles.ensure_reduced(
            &ctx,
            &doc,
            0,
            Some(&preview),
            region,
            Some(egui::ViewportId::ROOT),
        );
        assert_eq!(tiles.stroke_cache.as_ref().unwrap().1.id(), cache);
        let id = tiles.reduced[&None].texture.id();
        assert!(ctx.tex_manager().write().take_delta().set.contains_key(&id));
        tiles.end_stroke();
        tiles.ensure_reduced(&ctx, &doc, 0, None, region, None);
        let delta = ctx.tex_manager().write().take_delta();
        let egui::ImageData::Color(image) = &delta.set[&id][0].image;
        assert_eq!(image.size, tiles.reduced[&None].texture.size());
        assert!(image.pixels.iter().all(|p| p.a() == 0));
    }

    /// Lifting the pen must cost the tiles under the stroke, not the canvas.
    #[test]
    fn after_a_stroke_only_its_tiles_are_settled() {
        let mut editor = Editor::new(Document::new(2048, 2048, None).unwrap());
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        let region = ViewRegion {
            bounds: [0, 0, 2048, 2048],
            side: 256, // one overview pixel for 8 × 8, so a tile is 32 × 32
        };
        let uploaded = |tiles: &TileTextures| {
            let id = tiles.reduced[&None].texture.id();
            let delta = ctx.tex_manager().write().take_delta();
            let sets = delta.set.get(&id).map_or(&[][..], |sets| &sets[..]);
            sets.iter()
                .map(|set| {
                    let egui::ImageData::Color(image) = &set.image;
                    image.pixels.len()
                })
                .sum::<usize>()
        };
        // the settled picture, drawn once in full
        tiles.invalidate_document(&mut editor, &mut HashSet::new());
        let state = editor.state_id();
        tiles.ensure_reduced(&ctx, editor.document(), state, None, region, None);
        assert_eq!(uploaded(&tiles), 256 * 256);
        // a stroke in progress on one tile
        let key = (3, 4);
        let dabs = [(key, sumi_core::tile::Tile::filled([0., 0.5, 0., 0.5]))].into();
        let preview = StrokePreview {
            layer: editor.document().layers[0].id,
            tiles: &dabs,
            mask: &Default::default(),
        };
        tiles.invalidate(&Dirty::Tiles([key].into()));
        tiles.ensure_reduced(&ctx, editor.document(), state, Some(&preview), region, None);
        assert_eq!(uploaded(&tiles), 32 * 32);
        // the pen is up; the commit is a new state that names the same tile
        tiles.end_stroke();
        editor
            .apply(sumi_core::Command::Stroke {
                layer: editor.document().layers[0].id,
                brush: sumi_core::BrushParams::default(),
                points: vec![sumi_core::StrokePoint {
                    x: 900.,
                    y: 1150.,
                    pressure: 1.,
                    tip_angle: None,
                }],
                target: sumi_core::Target::Pixels,
                symmetry: None,
            })
            .unwrap();
        tiles.invalidate_document(&mut editor, &mut HashSet::new());
        let state = editor.state_id();
        tiles.ensure_reduced(&ctx, editor.document(), state, None, region, None);
        assert_eq!(uploaded(&tiles), 32 * 32);
        assert!(tiles.reduced[&None].approximate.is_empty());
        // a new selection is a new state, but nothing to draw
        editor.apply(sumi_core::Command::SelectAll).unwrap();
        tiles.invalidate_document(&mut editor, &mut HashSet::new());
        let state = editor.state_id();
        tiles.ensure_reduced(&ctx, editor.document(), state, None, region, None);
        assert_eq!(uploaded(&tiles), 0);
    }

    #[test]
    fn two_corner_undo_updates_two_patches_on_the_original_grid() {
        use sumi_core::{BrushParams, Command, StrokePoint, Target};
        let mut editor = Editor::new(Document::new(2048, 2048, None).unwrap());
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        let region = ViewRegion {
            bounds: [0, 0, 2048, 2048],
            side: 251,
        };
        for x in [64., 1984.] {
            editor
                .apply(Command::Stroke {
                    layer: editor.document().layers[0].id,
                    brush: BrushParams::default(),
                    points: vec![StrokePoint {
                        x,
                        y: x,
                        pressure: 1.,
                        tip_angle: None,
                    }],
                    target: Target::Pixels,
                    symmetry: None,
                })
                .unwrap();
        }
        let sync = |tiles: &mut TileTextures, editor: &mut Editor| {
            tiles.invalidate_document(editor, &mut HashSet::new());
            tiles.ensure_reduced(
                &ctx,
                editor.document(),
                editor.state_id(),
                None,
                region,
                None,
            );
        };
        sync(&mut tiles, &mut editor);
        let id = tiles.reduced[&None].texture.id();
        let delta = ctx.tex_manager().write().take_delta();
        let egui::ImageData::Color(initial) = &delta.set[&id][0].image;
        let mut merged = initial.pixels.clone();
        assert!(merged.iter().any(|p| p.a() > 0));
        tiles.defer_navigator = true;
        editor.undo().unwrap();
        sync(&mut tiles, &mut editor);
        tiles.defer_navigator = false;
        editor.undo().unwrap();
        sync(&mut tiles, &mut editor);
        let delta = ctx.tex_manager().write().take_delta();
        let updates = &delta.set[&id];
        assert_eq!(updates.len(), 2);
        let mut uploaded = 0;
        for patch in updates {
            let [x, y] = patch.pos.unwrap();
            let egui::ImageData::Color(image) = &patch.image;
            uploaded += image.pixels.len();
            for (dy, row) in image.pixels.chunks_exact(image.size[0]).enumerate() {
                let start = (y + dy) * initial.size[0] + x;
                merged[start..start + row.len()].copy_from_slice(row);
            }
        }
        assert_eq!(uploaded, 32 * 32 * 2);
        assert!(merged.iter().all(|p| p.a() == 0));
    }

    #[test]
    fn deferred_overview_patch_matches_full_image_at_fractional_zoom() {
        let mut doc = Document::new(1513, 721, None).unwrap();
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        let region = ViewRegion {
            bounds: [57, 35, 1511, 704],
            side: 369,
        };
        tiles.ensure_reduced(&ctx, &doc, 0, None, region, None);
        let id = tiles.reduced[&None].texture.id();
        let delta = ctx.tex_manager().write().take_delta();
        let egui::ImageData::Color(initial) = &delta.set[&id][0].image;
        let mut merged = initial.pixels.clone();
        tiles.defer_navigator = true;
        for k in [(4, 2), (5, 2)] {
            doc.layers[0]
                .tiles
                .insert(k, sumi_core::tile::Tile::filled([0.0, 0.25, 0.5, 0.5]));
            tiles.invalidate(&Dirty::Tiles([k].into()));
            tiles.ensure_reduced(&ctx, &doc, 0, None, region, None);
        }
        assert!(ctx.tex_manager().write().take_delta().set.is_empty());
        tiles.defer_navigator = false;
        tiles.ensure_reduced(&ctx, &doc, 0, None, region, None);
        let delta = ctx.tex_manager().write().take_delta();
        let update = &delta.set[&id][0];
        let [x, y] = update.pos.unwrap();
        let egui::ImageData::Color(patch) = &update.image;
        assert!(patch.pixels.len() < merged.len() / 4);
        for (dy, row) in patch.pixels.chunks_exact(patch.size[0]).enumerate() {
            let start = (y + dy) * initial.size[0] + x;
            merged[start..start + row.len()].copy_from_slice(row);
        }
        let (rgba, w, h) = sumi_core::io::preview_region(&doc, region.bounds, region.side).unwrap();
        let full = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
        assert_eq!(merged, full.pixels);
        // Same dimensions, different sampling grid: every pixel is replaced.
        let pan = ViewRegion {
            bounds: [55, 33, 1509, 702],
            ..region
        };
        tiles.ensure_reduced(&ctx, &doc, 0, None, pan, None);
        let delta = ctx.tex_manager().write().take_delta();
        let update = &delta.set[&id][0];
        assert_eq!(update.pos, Some([0, 0]));
        assert_eq!(update.image.size(), initial.size);
    }

    #[test]
    fn panning_only_uploads_visible_sparse_tiles_and_evicts_the_previous_view() {
        let mut doc = Document::new(100_000, 100_000, None).unwrap();
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        let area = Rect::from_min_size(Pos2::ZERO, vec2(256., 256.));
        let mut view = View::default();
        let near = (0, 0);
        let far = (390, 390);
        doc.layers[0].set_pixel(32, 32, [1., 0., 0., 1.]);
        doc.layers[0].set_pixel(99_999, 99_999, [0., 0., 1., 1.]);
        let region = ViewRegion::new(&doc, area, &view, 1.);
        assert_eq!(tiles.ensure(&ctx, &doc, 0, None, region), 1);
        assert!(tiles.texture(&near).is_some() && tiles.texture(&far).is_none());
        tiles.invalidate(&Dirty::Tiles([far].into()));
        assert_eq!(tiles.ensure(&ctx, &doc, 1, None, region), 0);
        view.center_on(area, pos2(99_920., 99_920.));
        let region = ViewRegion::new(&doc, area, &view, 1.);
        assert_eq!(tiles.ensure(&ctx, &doc, 1, None, region), 1);
        assert!(tiles.texture(&near).is_none() && tiles.texture(&far).is_some());
        doc.layers[0].tiles.remove(&far);
        tiles.invalidate(&Dirty::Tiles([far].into()));
        assert_eq!(tiles.ensure(&ctx, &doc, 2, None, region), 0);
        assert!(tiles.textures.is_empty());
    }

    #[test]
    fn live_stroke_uploads_only_the_main_view_and_keeps_distant_dabs_for_the_preview() {
        let doc = Document::new(100_000, 100_000, None).unwrap();
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        let area = Rect::from_min_size(Pos2::ZERO, vec2(256., 256.));
        let mut view = View::default();
        let main = ViewRegion::new(&doc, area, &view, 1.);
        tiles.track_main_region(main);
        let ink = sumi_core::tile::Tile::filled([0., 0., 0., 1.]);
        let dabs = [((0, 0), ink.clone()), ((390, 390), ink)].into();
        let masks = HashMap::new();
        let preview = StrokePreview {
            layer: doc.layers[0].id,
            tiles: &dabs,
            mask: &masks,
        };
        tiles.refresh_stroke(&ctx, &doc, 0, dabs.keys().copied().collect(), &preview);
        assert!(tiles.texture(&(0, 0)).is_some());
        assert!(tiles.texture(&(390, 390)).is_none());
        view.fit(area, doc.width, doc.height);
        let overview = ViewRegion::new(&doc, area, &view, 1.);
        tiles.ensure_reduced(&ctx, &doc, 0, Some(&preview), overview, None);
        let id = tiles.reduced[&None].texture.id();
        let delta = ctx.tex_manager().write().take_delta();
        let egui::ImageData::Color(rgba) = &delta.set[&id].last().unwrap().image;
        assert!(rgba.pixels.first().unwrap().a() > 0 && rgba.pixels.last().unwrap().a() > 0);
    }

    #[test]
    fn high_dpi_main_view_keeps_native_pixels_and_sizes_overviews_to_the_screen() {
        let mut doc = Document::new(100_000, 100_000, None).unwrap();
        doc.layers[0].set_pixel(4096, 4096, [1., 0., 0., 1.]);
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        let area = Rect::from_min_size(Pos2::ZERO, vec2(3000., 2500.));
        let view = View {
            zoom: 0.5,
            ..View::default()
        };
        let native = ViewRegion::new(&doc, area, &view, 2.);
        let (xs, ys) = native.tiles();
        assert!(xs.len() * ys.len() > FULL_VIEW_TILES);
        assert_eq!(tiles.ensure(&ctx, &doc, 0, None, native), 1);
        assert!(tiles.reduced.is_empty());
        assert!(tiles.texture(&(16, 16)).is_some());

        let main = Some(egui::ViewportId::ROOT);
        let reference = Some(egui::ViewportId::from_hash_of("reference"));
        let wide = ViewRegion {
            bounds: [0, 0, 100_000, 20_000],
            side: 4800,
        };
        assert_eq!(wide.reduced_side(main), 4096);
        assert_eq!(wide.reduced_side(reference), 1024);
        assert_eq!(wide.reduced_side(None), 384);
        let square = ViewRegion {
            bounds: [0, 0, 100_000, 100_000],
            side: 4096,
        };
        assert_eq!(square.reduced_side(main), 2048);
        let hd = ViewRegion {
            bounds: [0, 0, 40_000, 22_500],
            side: 1920,
        };
        assert_eq!(hd.reduced_side(main), 1920);
    }

    #[test]
    fn fitted_overview_covers_both_ends_and_invalidates_without_a_state_change() {
        let mut doc = Document::new(100_000, 100_000, None).unwrap();
        let ctx = egui::Context::default();
        let area = Rect::from_min_size(Pos2::ZERO, vec2(800., 600.));
        let mut view = View::default();
        view.fit(area, doc.width, doc.height);
        let fitted = view.zoom;
        view.zoom_at(area, area.center(), 1.);
        assert_eq!(fitted, view.zoom);
        let region = ViewRegion::new(&doc, area, &view, 1.);
        assert_eq!(region.bounds, [0, 0, 100_000, 100_000]);
        let mut tiles = TileTextures::default();
        let far = (390, 390);
        let ink = sumi_core::tile::Tile::filled([0., 0., 0., 1.]);
        doc.layers[0]
            .tiles
            .extend([((0, 0), ink.clone()), (far, ink)]);
        let slot = Some(ctx.viewport_id());
        // Replay image deltas as the renderer does. A patch to the far
        // corner must clear its pixels and leave the near corner intact.
        let mut images = HashMap::new();
        let mut uploaded_ends = |textures: &TileTextures, slot| {
            let image = &textures.reduced[&slot];
            let delta = ctx.tex_manager().write().take_delta();
            let id = image.texture.id();
            let updates = delta.set.get(&id)?;
            let [w, h] = image.texture.size();
            let pixels = images
                .entry(id)
                .or_insert_with(|| vec![Color32::TRANSPARENT; w * h]);
            for update in updates {
                let [x, y] = update.pos.unwrap_or_default();
                let egui::ImageData::Color(rgba) = &update.image;
                for (dy, row) in rgba.pixels.chunks_exact(rgba.size[0]).enumerate() {
                    let start = (y + dy) * w + x;
                    pixels[start..start + row.len()].copy_from_slice(row);
                }
            }
            Some((pixels.first()?.a(), pixels.last()?.a()))
        };
        assert_eq!(tiles.ensure(&ctx, &doc, 0, None, region), 0);
        assert!(tiles.textures.is_empty());
        assert!(uploaded_ends(&tiles, slot).is_some_and(|(a, b)| a > 0 && b > 0));
        tiles.ensure_reduced(&ctx, &doc, 0, None, region, None);
        assert!(tiles.navigator_size().unwrap()[0] <= 384);
        assert!(uploaded_ends(&tiles, None).is_some_and(|(a, b)| a > 0 && b > 0));
        tiles.ensure_reduced(&ctx, &doc, 0, None, region, None);
        assert_eq!(uploaded_ends(&tiles, None), None);
        doc.layers[0].tiles.remove(&far);
        tiles.invalidate(&Dirty::Tiles([far].into()));
        tiles.ensure_reduced(&ctx, &doc, 0, None, region, None);
        assert!(uploaded_ends(&tiles, None).is_some_and(|(a, b)| a > 0 && b == 0));
    }

    #[test]
    fn mixed_damage_counts_only_tiles_inside_the_canvas() {
        let doc = Document::new(257, 16, None).unwrap();
        let ctx = egui::Context::default();
        let mut tiles = TileTextures::default();
        assert_eq!(tiles.ensure_whole_fixture(&ctx, &doc, 0, None), 2);
        tiles.invalidate(&sumi_core::Dirty::Tiles(HashSet::from([
            (-1, 0),
            (0, -1),
            (1, 0),
            (2, 0),
            (0, 1),
        ])));
        assert_eq!(tiles.ensure_whole_fixture(&ctx, &doc, 0, None), 1);
        assert!(tiles.is_current());
        assert_eq!(tiles.textures.len(), 2);
    }
}
