//! The document: canvas size, paper, the layer tree and the selection, and
//! compositing.
//!
//! Compositing follows GrazySAI's `render_group` (`crates/paint-core/src/
//! document.rs`, commit 0dece6f, with `layer_source`, `layer_content` and
//! `touches`; MIT License, Copyright (c) 2026 grazyping; see
//! THIRD-PARTY-NOTICES.md), without the effects, paper, styles, adjustment
//! and animation layers sumi does not have:
//!
//! - Layers are drawn bottom to top. A layer and the clipping layers right
//!   above it form a group: the clipping layers are composited onto the
//!   base layer's own pixels (the base's color taken as opaque, its alpha
//!   kept), then the result goes onto the backdrop with the base's blend
//!   mode and opacity. A hidden (or 0 % opacity) base hides its clipping
//!   layers. A clipping layer at the bottom of a folder (or of the
//!   document) has nothing to clip to and is drawn normally, as is every
//!   clipping layer right above it. Clipping only works among siblings.
//! - A normal folder composites its visible children into a transparent
//!   buffer, which then goes onto the backdrop like a layer: the folder's
//!   mask applies, layers can clip to the folder, and the folder itself can
//!   clip to the layer below.
//! - A pass-through folder composites its children straight onto a copy of
//!   the backdrop and blends that copy into the backdrop by the folder's
//!   opacity × (1 − mask); its blend mode is not used. Nothing clips to it:
//!   clipping layers right above it are drawn normally
//!   (`Layer::takes_clips`).
//! - A layer mask multiplies the layer's (or folder's) pixels by
//!   `1 − value` before clipping layers and blending.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::blend::composite;
use crate::color::{CanvasBackground, Color};
use crate::error::{Error, Result};
use crate::layer::{Layer, LayerId, LayerInfo, LayerKind, RawBlock, VectorKind};
use crate::selection::{Mask, Tiles};
use crate::tile::{Px, TILE, TILE_I32, Tile, TileKey, expand};

/// SAI 2 reserves 0 for null and 1 for the canvas selection. It rejects
/// layer IDs above this limit.
pub const MAX_LAYER_ID: LayerId = 0xfffe_ffff;

/// Maximum layer count, excluding the canvas selection.
pub const MAX_LAYERS: usize = 8190;

/// A canvas: size, paper color and a tree of layers (`layers` is the top
/// level, index 0 = bottom; folders hold their own children).
#[derive(Clone, Debug)]
pub struct Document {
    pub width: u32,
    pub height: u32,
    /// Paper color under all layers; `None` means a transparent canvas.
    pub background: Option<Color>,
    canvas_background: CanvasBackground,
    pub layers: Vec<Layer>,
    /// The current selection; a mask without tiles means "no selection".
    /// Shared (`Arc`) so a stroke in progress and the undo history can hold
    /// it without copying; it is replaced as a whole, never edited in place.
    pub(crate) selection: Arc<Mask>,
    next_id: LayerId,
    // A restored or wrapped cursor may intentionally precede existing IDs.
    explicit_cursor: bool,
    /// Print resolution as `.sai2` stores it: dots per centimetre × 65536
    /// ([`DEFAULT_RESOLUTION`] = 96 dpi).
    pub resolution: u32,
    /// SAI 2's "Layer Effect Color" canvas setting (特殊效果的显色).
    /// Picks the paper/effect look (see `paper_fx`).
    pub effect_color: EffectColor,
    /// Parts of a `.sai2` file sumi does not understand, written back.
    pub file_extra: DocFileExtra,
}

/// 96 dpi in `.sai2` units (dots per centimetre × 65536).
pub const DEFAULT_RESOLUTION: u32 = 2_476_951;

/// SAI 2's "Layer Effect Color" setting (`.sai2` header tag at 0x3C).
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum EffectColor {
    /// 正常 (`norm`)
    #[default]
    Normal,
    /// 鲜艳 (`vivd`)
    Vivid,
    /// 深沉 (`deep`)
    Deep,
    /// 正片叠底 (`mult`)
    Multiply,
    /// Ver.1风格 (`ver1`)
    Ver1,
}

impl EffectColor {
    pub fn tag(self) -> &'static [u8; 4] {
        match self {
            EffectColor::Normal => b"norm",
            EffectColor::Vivid => b"vivd",
            EffectColor::Deep => b"deep",
            EffectColor::Multiply => b"mult",
            EffectColor::Ver1 => b"ver1",
        }
    }

    pub fn from_tag(tag: &[u8]) -> Option<Self> {
        Some(match tag {
            b"norm" => EffectColor::Normal,
            b"vivd" => EffectColor::Vivid,
            b"deep" => EffectColor::Deep,
            b"mult" => EffectColor::Multiply,
            b"ver1" => EffectColor::Ver1,
            _ => return None,
        })
    }
}

/// File-level parts of a `.sai2` file sumi keeps without understanding.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocFileExtra {
    /// Layer ID referenced by imported SAI header field 0x24.
    pub current_layer: LayerId,
    /// Table blocks that belong to no layer and are not regenerated on save
    /// (tag, data and the id they had).
    pub blocks: Vec<(RawBlock, u32)>,
    /// Independent mask block IDs in the imported file. Reserve them when
    /// adding layers; the writer assigns output mask IDs after all layers.
    pub mask_ids: Vec<LayerId>,
    /// Header bytes 0x12 and 0x13 (meaning unknown).
    pub flags: [u8; 2],
}

/// Largest canvas side accepted, in pixels.
pub const MAX_SIDE: u32 = 100_000;

/// Validate the SAI x64 canvas dimensions. Sparse documents allocate pixels
/// on first paint; operations that need a dense image budget it separately.
pub fn check_canvas_size(width: u32, height: u32) -> Result<()> {
    if width > MAX_SIDE {
        return Err(crate::Notice::CanvasTooWide { max: MAX_SIDE }.into());
    }
    if height > MAX_SIDE {
        return Err(crate::Notice::CanvasTooTall { max: MAX_SIDE }.into());
    }
    if width == 0 || height == 0 {
        return Err(crate::Notice::CanvasEmpty.into());
    }
    Ok(())
}

/// Deepest folder nesting accepted (SAI allows 10 levels below the top).
pub const MAX_DEPTH: usize = 10;

/// Where a layer sits in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    /// The folder it is in (`None` = top level).
    pub parent: Option<LayerId>,
    /// Position among its siblings, 0 = bottom.
    pub index: usize,
    /// Nesting depth, 0 = top level.
    pub depth: usize,
}

impl Document {
    /// A new canvas with one empty layer named like SAI's "图层1" in the interface language.
    pub fn new(width: u32, height: u32, background: Option<Color>) -> Result<Self> {
        check_canvas_size(width, height)?;
        let mut doc = Document {
            width,
            height,
            background,
            canvas_background: CanvasBackground::from_paper(background),
            layers: Vec::new(),
            selection: Arc::new(Mask::new()),
            next_id: 2,
            explicit_cursor: false,
            resolution: DEFAULT_RESOLUTION,
            effect_color: EffectColor::Normal,
            file_extra: DocFileExtra::default(),
        };
        let id = doc.alloc_id();
        doc.layers.push(Layer::new(id, crate::names::layer(1)));
        Ok(doc)
    }

    /// The mode and custom color, also honoring callers that set `background` directly.
    pub fn canvas_background(&self) -> CanvasBackground {
        if self.canvas_background.paper() == self.background {
            self.canvas_background
        } else {
            let mut settings = CanvasBackground::from_paper(self.background);
            if settings.mode != 0x21 {
                settings.color = self.canvas_background.color;
            }
            settings
        }
    }

    pub fn set_canvas_background(&mut self, settings: CanvasBackground) -> CanvasBackground {
        let previous = self.canvas_background();
        self.background = settings.paper();
        self.canvas_background = settings;
        previous
    }

    /// The current selection (no tiles = nothing selected, painting is
    /// allowed everywhere). Change it with the selection commands.
    pub fn selection(&self) -> &Mask {
        &self.selection
    }

    /// A shared handle to the current selection, e.g. for
    /// [`crate::StrokeBuilder::with_selection`].
    pub fn selection_arc(&self) -> Arc<Mask> {
        Arc::clone(&self.selection)
    }

    /// Bounds of the selection (x0, y0, x1, y1; x1 and y1 exclusive), or
    /// `None` when nothing is selected.
    pub fn selection_bounds(&self) -> Option<(i32, i32, i32, i32)> {
        self.selection.bounds()
    }

    /// The id the next new layer gets (for saving the exact state).
    pub fn next_id(&self) -> LayerId {
        if !self.explicit_cursor {
            // Callers can assemble a new tree with IDs of their own.
            let max = self.layers.iter().map(Layer::max_id).max().unwrap_or(0);
            if max < MAX_LAYER_ID {
                return self.next_id.max(max + 1);
            }
        }
        self.next_id
    }

    /// Restore the allocation cursor, including a cursor that already wrapped.
    pub fn set_next_id(&mut self, id: LayerId) {
        self.explicit_cursor = true;
        self.next_id = id;
        self.sync_next_id();
    }

    /// Replace the selection as a whole (restoring a saved state; edits go
    /// through the selection commands).
    pub fn restore_selection(&mut self, selection: Arc<Mask>) {
        self.selection = selection;
    }

    /// A fresh layer id, unique in the whole tree.
    pub fn alloc_id(&mut self) -> LayerId {
        self.sync_next_id();
        let id = self.next_id;
        self.advance_id();
        id
    }

    fn advance_id(&mut self) {
        if self.next_id == MAX_LAYER_ID {
            self.explicit_cursor = true;
            self.next_id = 2;
        } else {
            self.next_id += 1;
        }
    }

    /// Sumi keeps a circular cursor. It moves forward even while the caller
    /// is still building a subtree outside the document. Layer-owned raw
    /// blocks use the owner ID; document and mask blocks can have independent IDs.
    pub(crate) fn sync_next_id(&mut self) {
        self.next_id = self.next_id();
        if !(2..=MAX_LAYER_ID).contains(&self.next_id) {
            self.next_id = 2;
        }
        while self.layer(self.next_id).is_ok()
            || self.file_extra.mask_ids.contains(&self.next_id)
            || self
                .file_extra
                .blocks
                .iter()
                .any(|(_, id)| *id == self.next_id)
        {
            self.advance_id();
        }
    }

    /// Path of child indices from the top level down to the layer.
    pub fn path_of(&self, id: LayerId) -> Option<Vec<usize>> {
        fn go(layers: &[Layer], id: LayerId, path: &mut Vec<usize>) -> bool {
            for (i, l) in layers.iter().enumerate() {
                path.push(i);
                if l.id == id || go(l.children(), id, path) {
                    return true;
                }
                path.pop();
            }
            false
        }
        let mut path = Vec::new();
        go(&self.layers, id, &mut path).then_some(path)
    }

    fn at_path(&self, path: &[usize]) -> Option<&Layer> {
        let (first, rest) = path.split_first()?;
        let mut l = self.layers.get(*first)?;
        for i in rest {
            l = l.children.as_ref()?.get(*i)?;
        }
        Some(l)
    }

    fn at_path_mut(&mut self, path: &[usize]) -> Option<&mut Layer> {
        let (first, rest) = path.split_first()?;
        let mut l = self.layers.get_mut(*first)?;
        for i in rest {
            l = l.children.as_mut()?.get_mut(*i)?;
        }
        Some(l)
    }

    /// Where a layer is: its folder, its index among its siblings, its depth.
    pub fn location(&self, id: LayerId) -> Result<Location> {
        let path = self.path_of(id).ok_or(Error::NoSuchLayer(id))?;
        let parent = match path.len() {
            1 => None,
            n => self.at_path(&path[..n - 1]).map(|l| l.id),
        };
        Ok(Location {
            parent,
            index: *path.last().unwrap_or(&0),
            depth: path.len() - 1,
        })
    }

    /// Index of a layer among its siblings (0 = bottom).
    pub fn index_of(&self, id: LayerId) -> Result<usize> {
        self.location(id).map(|l| l.index)
    }

    /// A layer anywhere in the tree.
    /// Layer `id` (with its children) as data for
    /// [`crate::Command::InsertLayerData`] in another document.
    pub fn layer_data(&self, id: LayerId) -> Result<Vec<u8>> {
        crate::command::spill::encode_layer(self.layer(id)?)
    }

    pub fn layer(&self, id: LayerId) -> Result<&Layer> {
        self.path_of(id)
            .and_then(|p| self.at_path(&p))
            .ok_or(Error::NoSuchLayer(id))
    }

    pub fn layer_mut(&mut self, id: LayerId) -> Result<&mut Layer> {
        let path = self.path_of(id).ok_or(Error::NoSuchLayer(id))?;
        self.at_path_mut(&path).ok_or(Error::NoSuchLayer(id))
    }

    /// A raster layer (folders are refused with a clear error).
    /// A layer with pixels: not a folder, not a vector layer.
    pub fn raster(&self, id: LayerId) -> Result<&Layer> {
        let l = self.layer(id)?;
        check_raster(l)?;
        Ok(l)
    }

    /// A layer the magic wand and bucket can sample: raster layers, and
    /// pen, shape and text layers by their drawn pixels (kept in `tiles`).
    pub fn sample_layer(&self, id: LayerId) -> Result<&Layer> {
        let l = self.layer(id)?;
        match l.kind() {
            LayerKind::Vector if l.linework.is_some() || l.text.is_some() => Ok(l),
            _ => {
                check_raster(l)?;
                Ok(l)
            }
        }
    }

    pub fn raster_mut(&mut self, id: LayerId) -> Result<&mut Layer> {
        let l = self.layer_mut(id)?;
        check_raster(l)?;
        Ok(l)
    }

    /// Whether any layer contains unsupported vector data.
    pub fn has_foreign(&self) -> bool {
        self.walk().iter().any(|l| l.foreign.is_some())
    }

    /// Refuse an operation that would move pixels of the whole canvas while
    /// a vector layer (whose content sumi cannot move) is in it.
    pub fn check_no_foreign(&self, what: &str) -> Result<()> {
        if self.has_foreign() {
            return Err(Error::Invalid(format!(
                "cannot {what}: the document has unsupported vector layers which sumi cannot transform yet"
            )));
        }
        Ok(())
    }

    /// The layers of a folder (`Some(id)`) or the top level (`None`),
    /// bottom to top.
    pub fn siblings(&self, parent: Option<LayerId>) -> Result<&[Layer]> {
        match parent {
            None => Ok(&self.layers),
            Some(id) => self
                .layer(id)?
                .children
                .as_deref()
                .ok_or_else(|| not_folder_error(id)),
        }
    }

    pub fn siblings_mut(&mut self, parent: Option<LayerId>) -> Result<&mut Vec<Layer>> {
        match parent {
            None => Ok(&mut self.layers),
            Some(id) => self
                .layer_mut(id)?
                .children
                .as_mut()
                .ok_or_else(|| not_folder_error(id)),
        }
    }

    /// Every layer, depth first: a folder before its children, siblings
    /// bottom to top.
    pub fn walk(&self) -> Vec<&Layer> {
        self.layers.iter().flat_map(Layer::walk).collect()
    }

    /// Call `f` on every layer, depth first (as [`Self::walk`]); a folder
    /// is visited before its children.
    pub fn for_each_layer_mut(&mut self, mut f: impl FnMut(&mut Layer)) {
        fn go(layers: &mut [Layer], f: &mut dyn FnMut(&mut Layer)) {
            for l in layers {
                f(l);
                if let Some(c) = l.children.as_mut() {
                    go(c, f);
                }
            }
        }
        go(&mut self.layers, &mut f);
    }

    /// True when `ancestor` is `id` or a folder that contains it.
    pub fn contains(&self, ancestor: LayerId, id: LayerId) -> bool {
        self.layer(ancestor)
            .is_ok_and(|a| a.walk().iter().any(|l| l.id == id))
    }

    /// SAI header 0x34 identifies at most one active symmetry layer, including
    /// a ruler with an opaque payload. The row switch is independent of folders.
    pub fn active_symmetry_ruler(&self) -> Option<&Layer> {
        self.walk()
            .into_iter()
            .find(|l| l.is_symmetry_ruler() && l.props.visible)
    }

    pub fn active_perspective_ruler(&self) -> Option<&Layer> {
        fn active(layers: &[Layer]) -> Option<&Layer> {
            layers
                .iter()
                .rev()
                .filter(|l| l.props.visible)
                .find_map(|l| {
                    if l.pers.is_some() {
                        Some(l)
                    } else {
                        active(l.children())
                    }
                })
        }
        active(&self.layers)
    }

    /// Number of raster layers in the whole tree.
    pub fn raster_count(&self) -> usize {
        self.walk().iter().filter(|l| l.is_raster()).count()
    }

    /// What the outside world sees of every layer, depth first: a folder
    /// before its children, siblings bottom to top (so the top level reads
    /// bottom to top like before folders existed). `parent`, `index` and
    /// `depth` give each layer's place in the tree.
    pub fn layer_infos(&self) -> Vec<LayerInfo> {
        fn go(layers: &[Layer], parent: Option<LayerId>, depth: usize, out: &mut Vec<LayerInfo>) {
            for (index, l) in layers.iter().enumerate() {
                out.push(LayerInfo {
                    id: l.id,
                    parent,
                    index,
                    depth,
                    kind: l.kind(),
                    vector: l
                        .text
                        .as_ref()
                        .map(|_| VectorKind::Text)
                        .or_else(|| l.grid.as_ref().map(|_| VectorKind::PerspectiveGrid))
                        .or_else(|| l.is_symmetry_ruler().then_some(VectorKind::SymmetryRuler))
                        .or_else(|| l.foreign.as_ref().map(|f| f.kind))
                        .or_else(|| {
                            l.linework.as_ref().map(|w| match w.kind {
                                crate::linework::LineworkKind::Ink => VectorKind::Linework,
                                crate::linework::LineworkKind::Shape => VectorKind::Shape,
                            })
                        }),
                    paths: l.linework.as_ref().map(|w| w.path_count()),
                    text: l.text.as_ref().map(|t| t.plain_text()),
                    grid: l.grid.as_deref().map(crate::layer::GridInfo::from),
                    name: l.props.name.clone(),
                    opacity: l.props.opacity,
                    visible: l.props.visible,
                    blend: l.props.blend,
                    clipping: l.props.clipping,
                    pass_through: l.is_folder() && l.props.pass_through,
                    has_mask: l.mask.is_some(),
                    mask_enabled: l.mask.as_ref().is_some_and(|m| m.enabled),
                    locks: l.props.locks,
                    selection_source: l.props.selection_source,
                    paper: l.props.paper.as_ref().map(|p| p.name.clone()),
                    effects: [
                        l.props.fringe.as_ref().map(|_| "fringe".to_string()),
                        l.props.binary.as_ref().map(|_| "binary".to_string()),
                    ]
                    .into_iter()
                    .flatten()
                    .collect(),
                    tiles: l.tiles.len(),
                    children: l.children().len(),
                });
                go(l.children(), Some(l.id), depth + 1, out);
            }
        }
        let mut out = Vec::new();
        go(&self.layers, None, 0, &mut out);
        out
    }

    /// Number of tiles across and down the canvas.
    pub fn tile_grid(&self) -> (i32, i32) {
        (
            (self.width as i32 + TILE_I32 - 1) / TILE_I32,
            (self.height as i32 + TILE_I32 - 1) / TILE_I32,
        )
    }

    /// Display tiles depending on changed raw pixel tiles. The water fringe samples
    /// alpha across tile boundaries, but cannot add coverage to an empty neighbor.
    pub fn composite_damage(
        &self,
        layer: LayerId,
        changed: impl Iterator<Item = TileKey>,
    ) -> HashSet<TileKey> {
        let Ok(layer) = self.layer(layer) else {
            return changed.collect();
        };
        if layer.props.fringe.as_ref().is_none_or(|f| f.strength == 0) {
            return changed.collect();
        }
        let (width, height) = self.tile_grid();
        let mut keys = HashSet::new();
        for key @ (x, y) in changed {
            keys.insert(key);
            // The fringe radius is at most 15 pixels, less than a tile.
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let neighbor = (x.saturating_add(dx), y.saturating_add(dy));
                    if (0..width).contains(&neighbor.0)
                        && (0..height).contains(&neighbor.1)
                        && layer.tiles.contains_key(&neighbor)
                    {
                        keys.insert(neighbor);
                    }
                }
            }
        }
        keys
    }

    /// Display tiles that may look different in `self` than in `older`, a
    /// state of the same document it was cloned from (an AI call's live
    /// view and result replace the shown document as a whole). Tiles are
    /// compared by identity: a tile not changed since the clone shares its
    /// pixels. `None` means everything: the canvas, paper, layer tree or a
    /// layer's display settings differ.
    pub fn display_damage(&self, older: &Document) -> Option<HashSet<TileKey>> {
        if self.width != older.width
            || self.height != older.height
            || self.background != older.background
            || self.canvas_background() != older.canvas_background()
            || self.effect_color != older.effect_color
        {
            return None;
        }
        let mut keys = HashSet::new();
        same_layers(&self.layers, &older.layers, &mut |new, old| {
            let changed = changed_tiles(new, old);
            keys.extend(self.composite_damage(new.id, changed.into_iter()));
        })
        .then_some(keys)
    }

    /// Pixel size of tile `key` inside the canvas (edge tiles are smaller).
    pub fn tile_extent(&self, key: TileKey) -> (usize, usize) {
        let w = (self.width as i64 - i64::from(key.0) * TILE as i64).clamp(0, TILE as i64);
        let h = (self.height as i64 - i64::from(key.1) * TILE as i64).clamp(0, TILE as i64);
        (w as usize, h as usize)
    }

    /// Compare the stored pixels inside the canvas. Missing tiles are transparent.
    pub fn tile_pixels_changed(
        &self,
        key: TileKey,
        before: Option<&Tile>,
        after: Option<&Tile>,
    ) -> bool {
        if key.0 < 0 || key.1 < 0 {
            return false;
        }
        let (w, h) = self.tile_extent(key);
        match (before, after) {
            (Some(a), Some(b)) => {
                !a.shares_pixels(b)
                    && (0..h).any(|y| {
                        let row = y * TILE..y * TILE + w;
                        a.raw()[row.clone()] != b.raw()[row]
                    })
            }
            (Some(t), None) | (None, Some(t)) => {
                (0..h).any(|y| t.raw()[y * TILE..y * TILE + w].iter().any(|p| p[3] != 0))
            }
            (None, None) => false,
        }
    }

    /// How layer paper changes paint: the 效果颜色 as `texture::fx_of`.
    fn paper_fx(&self) -> u8 {
        crate::texture::fx_of(self.effect_color.tag())
    }

    fn paper(&self) -> Px {
        match self.background {
            Some(c) => {
                let [r, g, b] = c.to_f32();
                [r, g, b, 1.0]
            }
            None => [0.0; 4],
        }
    }

    /// Composite one tile into `buf` (premultiplied, `TILE × TILE`), with an
    /// optional in-progress stroke shown on its layer (or its mask).
    pub fn composite_tile(
        &self,
        key: TileKey,
        preview: Option<&StrokePreview<'_>>,
        buf: &mut [Px],
    ) {
        buf.fill(self.paper());
        // strip by strip: every buffer is a strip, so all the workers'
        // buffers stay in the caches (whole tiles of 1 MiB each made more
        // workers slower than two)
        let fringe = FringeMemo::default();
        for start in (0..TILE * TILE).step_by(STRIP) {
            let span = start..start + STRIP;
            render_group(
                &self.layers,
                key,
                &mut buf[span.clone()],
                &Rcx {
                    preview,
                    fx: self.paper_fx(),
                    size: (self.width as i32, self.height as i32),
                    cache: None,
                    span,
                    fringe: Some(&fringe),
                },
            );
        }
    }

    /// The visible layers flattened without the paper, as premultiplied
    /// tiles (only tiles with something visible). This is the "merged image"
    /// the magic wand can sample, as in SAI.
    pub fn flattened_tiles(&self) -> Tiles {
        // A single visible normal layer over transparency at opacity one
        // has no blend rounding. Still normalize raw channels, drop empty
        // tiles and keep the entire edge tiles, just like render_group.
        // Do not apply this shortcut to a hidden clipping base or folder.
        if let [layer] = self.layers.as_slice()
            && layer.props.visible
            && layer.props.opacity == 1.0
            && layer.props.blend == crate::BlendMode::Normal
            && !layer.is_folder()
            && layer.grid.is_none()
            && layer.symm.is_none()
            && layer.active_mask().is_none()
            && layer.props.paper.is_none()
            && layer.props.fringe.is_none()
            && layer.props.binary.is_none()
        {
            let (w, h) = self.tile_grid();
            // Keys only live as long as the immutable layer borrow. A
            // solid fill often reuses one buffer across most of the canvas.
            let mut copies = HashMap::new();
            let mut result = Tiles::new();
            for (&(x, y), tile) in &layer.tiles {
                if (0..w).contains(&x)
                    && (0..h).contains(&y)
                    && let Some(t) = copies
                        .entry(tile.pixels_id())
                        .or_insert_with(|| tile.normalized())
                {
                    result.insert((x, y), t.clone());
                }
            }
            return result;
        }
        self.flattened_composite()
    }

    fn flattened_composite(&self) -> Tiles {
        let cx = Rcx {
            preview: None,
            fx: self.paper_fx(),
            size: (self.width as i32, self.height as i32),
            cache: None,
            span: 0..TILE * TILE,
            fringe: None,
        };
        let keys: Vec<TileKey> = self
            .all_tiles()
            .filter(|&key| self.layers.iter().any(|l| touches(l, key, &cx)))
            .collect();
        par_tiles(&keys, |key, buf| {
            buf.fill([0.0; 4]);
            render_group(
                &self.layers,
                key,
                buf,
                &Rcx {
                    preview: None,
                    fx: self.paper_fx(),
                    size: (self.width as i32, self.height as i32),
                    cache: None,
                    span: 0..TILE * TILE,
                    fringe: None,
                },
            );
            Tile::from_f32(buf)
        })
        .into_iter()
        .zip(keys)
        .filter(|(t, _)| !t.is_empty())
        .map(|(t, k)| (k, t))
        .collect()
    }

    /// Visible marked raster layers, composited with the existing tree,
    /// clipping groups, blend modes, opacity and masks, without paper.
    /// Unmarked raster layers are hidden (including clipping bases); folder
    /// properties still apply, but their selection-source flag is ignored.
    /// No marked layers yields an empty, fully transparent image.
    pub fn marked_tiles(&self) -> Tiles {
        fn filter(layers: &mut [Layer]) {
            for layer in layers {
                if let Some(children) = &mut layer.children {
                    filter(children);
                } else {
                    layer.props.visible &= layer.props.selection_source && layer.foreign.is_none();
                }
            }
        }
        let mut layers = self.layers.clone();
        filter(&mut layers);
        self.group_content(&layers)
    }

    /// Every tile key of the canvas, row by row.
    fn all_tiles(&self) -> impl Iterator<Item = TileKey> + use<> {
        let (tiles_x, tiles_y) = self.tile_grid();
        (0..tiles_y).flat_map(move |ty| (0..tiles_x).map(move |tx| (tx, ty)))
    }

    /// A folder's content as it shows inside the folder (children
    /// composited into a transparent buffer, without the folder's own mask,
    /// opacity or blend mode), as premultiplied tiles over the canvas. Used
    /// to merge a folder into one layer.
    pub fn folder_content(&self, id: LayerId) -> Result<Tiles> {
        let folder = self.layer(id)?;
        let children = folder
            .children
            .as_deref()
            .ok_or_else(|| not_folder_error(id))?;
        Ok(self.group_content(children))
    }

    /// `layers` (bottom to top, not necessarily in the document) composited
    /// on their own into a transparent buffer, as premultiplied tiles over
    /// this canvas (only tiles with something visible). Hidden layers do
    /// not show, as everywhere.
    pub fn group_content(&self, children: &[Layer]) -> Tiles {
        let cx = Rcx {
            preview: None,
            fx: self.paper_fx(),
            size: (self.width as i32, self.height as i32),
            cache: None,
            span: 0..TILE * TILE,
            fringe: None,
        };
        let keys: Vec<TileKey> = self
            .all_tiles()
            .filter(|&key| {
                children
                    .iter()
                    .any(|c| c.props.visible && touches(c, key, &cx))
            })
            .collect();
        par_tiles(&keys, |key, buf| {
            buf.fill([0.0; 4]);
            render_group(
                children,
                key,
                buf,
                &Rcx {
                    preview: None,
                    fx: self.paper_fx(),
                    size: (self.width as i32, self.height as i32),
                    cache: None,
                    span: 0..TILE * TILE,
                    fringe: None,
                },
            );
            let (ew, eh) = self.tile_extent(key);
            // only the canvas part is kept, like every other layer
            for (i, p) in buf.iter_mut().enumerate() {
                if i % TILE >= ew || i / TILE >= eh {
                    *p = [0.0; 4];
                }
            }
            Tile::from_f32(buf)
        })
        .into_iter()
        .zip(keys)
        .filter(|(t, _)| !t.is_empty())
        .map(|(t, k)| (k, t))
        .collect()
    }

    /// The color at pixel (`x`, `y`) as SAI's color picker sees it: the
    /// picture as shown (layers over the paper), or with `layer` one
    /// layer's own pixels (a folder: its layers as they show inside it).
    /// Premultiplied; `None` outside the canvas.
    pub fn pick_color(&self, x: i32, y: i32, layer: Option<LayerId>) -> Result<Option<Px>> {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return Ok(None);
        }
        let key = crate::tile::tile_key(x, y);
        let i = (y.rem_euclid(TILE_I32) * TILE_I32 + x.rem_euclid(TILE_I32)) as usize;
        Ok(Some(match layer {
            None => {
                let mut buf = vec![[0.0; 4]; TILE * TILE];
                self.composite_tile(key, None, &mut buf);
                buf[i]
            }
            Some(id) => {
                let l = self.layer(id)?;
                if l.is_folder() {
                    let mut buf = vec![[0.0; 4]; TILE * TILE];
                    render_group(
                        l.children(),
                        key,
                        &mut buf,
                        &Rcx {
                            preview: None,
                            fx: self.paper_fx(),
                            size: (self.width as i32, self.height as i32),
                            cache: None,
                            span: 0..TILE * TILE,
                            fringe: None,
                        },
                    );
                    buf[i]
                } else {
                    l.pixel(x, y)
                }
            }
        }))
    }

    /// One flattened tile as straight RGBA8, cropped to the canvas
    /// (`tile_extent(key)` pixels, row-major).
    pub fn render_tile_rgba8(&self, key: TileKey, preview: Option<&StrokePreview<'_>>) -> Vec<u8> {
        let mut buf = vec![[0.0; 4]; TILE * TILE];
        self.tile_rgba8(key, preview, &mut buf)
    }

    /// True when this tile can differ from the uniform canvas paper.
    pub fn tile_has_content(&self, key: TileKey, preview: Option<&StrokePreview<'_>>) -> bool {
        let cx = Rcx {
            preview,
            fx: self.paper_fx(),
            size: (self.width as i32, self.height as i32),
            cache: None,
            span: 0..TILE * TILE,
            fringe: None,
        };
        self.layers
            .iter()
            .any(|l| l.props.visible && touches(l, key, &cx))
    }

    pub fn paper_rgba8(&self) -> [u8; 4] {
        unpremultiply_u8(self.paper())
    }

    /// Candidate composite tiles inside a nonempty, clipped pixel region.
    /// For a small crop probe its grid. For a sparse overview enumerate the
    /// stored tile keys, so empty space contributes only the paper color.
    pub(crate) fn content_keys_in_region(&self, [x0, y0, x1, y1]: [u32; 4]) -> Vec<TileKey> {
        let t = TILE as u32;
        let xs = (x0 / t) as i32..x1.div_ceil(t) as i32;
        let ys = (y0 / t) as i32..y1.div_ceil(t) as i32;
        let layers = self.walk();
        let stored: usize = layers.iter().map(|l| l.tiles.len()).sum();
        if stored < xs.len() * ys.len() {
            let keys: HashSet<_> = layers
                .iter()
                .flat_map(|l| l.tiles.keys().copied())
                .filter(|(x, y)| xs.contains(x) && ys.contains(y))
                .collect();
            keys.into_iter()
                .filter(|&k| self.tile_has_content(k, None))
                .collect()
        } else {
            ys.flat_map(|y| xs.clone().map(move |x| (x, y)))
                .filter(|&k| self.tile_has_content(k, None))
                .collect()
        }
    }

    /// [`Self::render_tile_rgba8`] with a scratch buffer.
    fn tile_rgba8(
        &self,
        key: TileKey,
        preview: Option<&StrokePreview<'_>>,
        buf: &mut [Px],
    ) -> Vec<u8> {
        let (w, h) = self.tile_extent(key);
        self.composite_tile(key, preview, buf);
        display::rgba8::<false>(buf, w, h)
    }

    /// [`Self::render_tile_rgba8`] for many tiles, on all cores; results in
    /// the order of `keys`.
    pub fn render_tiles_rgba8(
        &self,
        keys: &[TileKey],
        preview: Option<&StrokePreview<'_>>,
    ) -> Vec<Vec<u8>> {
        par_tiles(keys, |key, buf| self.tile_rgba8(key, preview, buf))
    }

    /// [`Self::render_rgba8`] of the area `[x0, y0, x1, y1]` only (x1/y1
    /// exclusive, inside the canvas): `(x1 - x0) * (y1 - y0) * 4` bytes.
    /// Only the tiles under the area are composited.
    pub fn render_region_rgba8(&self, [x0, y0, x1, y1]: [u32; 4]) -> Vec<u8> {
        let (x1, y1) = (x1.min(self.width), y1.min(self.height));
        let (rw, rh) = (
            x1.saturating_sub(x0) as usize,
            y1.saturating_sub(y0) as usize,
        );
        let mut out = self.paper_rgba8().repeat(rw * rh);
        if rw == 0 || rh == 0 {
            return out;
        }
        let t = TILE as u32;
        let keys = self.content_keys_in_region([x0, y0, x1, y1]);
        // 64 tiles a batch keep every worker busy; their RGBA8 is 16 MiB.
        // Copying each tile into the area is cheap beside compositing it, and
        // export bands are one tile row (`io::render_bands`), so writing
        // straight into `out` from the workers was judged not worth it.
        for batch in keys.chunks(64) {
            for (&key, rgba) in batch.iter().zip(self.render_tiles_rgba8(batch, None)) {
                let (tw, th) = self.tile_extent(key);
                let (kx, ky) = (key.0 as u32 * t, key.1 as u32 * t);
                // the part of this tile inside the area
                let (ax, bx) = (x0.max(kx), x1.min(kx + tw as u32));
                let (ay, by) = (y0.max(ky), y1.min(ky + th as u32));
                if ax >= bx || ay >= by {
                    continue;
                }
                let n = (bx - ax) as usize * 4;
                for y in ay..by {
                    let src = ((y - ky) as usize * tw + (ax - kx) as usize) * 4;
                    let dst = ((y - y0) as usize * rw + (ax - x0) as usize) * 4;
                    out[dst..dst + n].copy_from_slice(&rgba[src..src + n]);
                }
            }
        }
        out
    }

    /// Flatten every visible layer over the paper into straight-alpha RGBA8,
    /// row-major, `width * height * 4` bytes.
    pub fn render_rgba8(&self) -> Vec<u8> {
        self.render_region_rgba8([0, 0, self.width, self.height])
    }
}

/// `composite(Normal, dst, expand(s), op)`, written out for the hot loop
/// (same operations in the same order, so the same result).
#[inline]
#[cfg_attr(target_arch = "x86_64", allow(dead_code))]
pub(crate) fn normal_over(dst: Px, s: crate::tile::Px16, op: f32) -> Px {
    let s = expand(s);
    let sa = s[3] * op;
    if sa <= 0.0 {
        return dst;
    }
    let da = dst[3];
    let inv = 1.0 - sa;
    [
        s[0] * op + dst[0] * inv,
        s[1] * op + dst[1] * inv,
        s[2] * op + dst[2] * inv,
        sa + da - sa * da,
    ]
}

/// [`normal_over`] for a row of pixels: `dst[i] = normal_over(dst[i],
/// src[i], op)` where `src[i]` has any alpha, else left alone.
pub(crate) fn normal_over_row(dst: &mut [Px], src: &[crate::tile::Px16], op: f32) {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: SSE2 is part of x86_64.
        unsafe { normal_over_row_sse2(dst, src, op) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    for (d, s) in dst.iter_mut().zip(src) {
        if s[3] != 0 {
            *d = normal_over(*d, *s, op);
        }
    }
}

/// One pixel per SSE register, with the same operations in the same order
/// as [`normal_over`] (no fused multiply-add), so the result is bit for bit
/// the same: the scalar loop spent about 12 cycles a pixel, which made the
/// plain blend the largest part of a composite.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn normal_over_row_sse2(dst: &mut [Px], src: &[crate::tile::Px16], op: f32) {
    use std::arch::x86_64::*;
    let inv_one = _mm_set1_ps(1.0 / crate::tile::ONE as f32);
    let opv = _mm_set1_ps(op);
    let one = _mm_set1_ps(1.0);
    let zero = _mm_setzero_si128();
    // lanes 0–2 (color) from one value, lane 3 (alpha) from another
    let color = _mm_castsi128_ps(_mm_set_epi32(0, -1, -1, -1));
    // A stored alpha is at least 1/ONE, and rounding a product is monotonic:
    // when (1/ONE)·op is positive, every effective alpha below is too, and
    // the per-pixel check (the scalar blend's "product is 0" rule) can only
    // matter for a vanishing or invalid opacity.
    // (NaN compares as unordered: it keeps the check)
    let check = ((1.0 / crate::tile::ONE as f32) * op).partial_cmp(&0.0)
        != Some(std::cmp::Ordering::Greater);
    for (d, s) in dst.iter_mut().zip(src) {
        if s[3] == 0 {
            continue;
        }
        // SAFETY: `s` is 4 × u16 (8 bytes) and `d` 4 × f32 (16 bytes);
        // both loads and the store are unaligned.
        unsafe {
            let raw = _mm_loadl_epi64(s.as_ptr().cast());
            // u16 → i32 → f32 is exact, then × 1/ONE as `expand` does
            let sf = _mm_mul_ps(_mm_cvtepi32_ps(_mm_unpacklo_epi16(raw, zero)), inv_one);
            let sop = _mm_mul_ps(sf, opv);
            let sa = _mm_shuffle_ps::<0xFF>(sop, sop);
            if check && _mm_cvtss_f32(sa) <= 0.0 {
                continue;
            }
            let dv = _mm_loadu_ps(d.as_ptr());
            let inv = _mm_sub_ps(one, sa);
            // s·op + d·inv
            let c = _mm_add_ps(sop, _mm_mul_ps(dv, inv));
            // sa + da − sa·da
            let a = _mm_sub_ps(_mm_add_ps(sa, dv), _mm_mul_ps(sa, dv));
            let out = _mm_or_ps(_mm_and_ps(color, c), _mm_andnot_ps(color, a));
            _mm_storeu_ps(d.as_mut_ptr(), out);
        }
    }
}

#[cfg(test)]
#[test]
fn simd_normal_over_matches_the_scalar_one_bit_for_bit() {
    // a small LCG: deterministic, no dependency
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as u32
    };
    let n = 4096;
    let src: Vec<crate::tile::Px16> = (0..n)
        .map(|i| {
            let a = match i % 7 {
                0 => 0,
                1 => crate::tile::ONE,
                _ => (next() % (u32::from(crate::tile::ONE) + 1)) as u16,
            };
            let c = |v: u32| (v % (u32::from(a) + 1)) as u16;
            [c(next()), c(next()), c(next()), a]
        })
        .collect();
    let dst: Vec<Px> = (0..n)
        .map(|i| {
            let a = (next() % 1001) as f32 / 1000.0;
            let c = |v: u32| (v % 1001) as f32 / 1000.0 * a;
            if i % 11 == 0 {
                [-0.0, 0.0, -0.0, 0.0]
            } else {
                [c(next()), c(next()), c(next()), a]
            }
        })
        .collect();
    // the last ones make some or all effective alphas round to zero
    for op in [
        1.0,
        0.7,
        0.28,
        0.01,
        0.999_9,
        0.0,
        1e-30,
        1e-36,
        1e-40,
        1e-45,
        f32::MIN_POSITIVE,
    ] {
        let mut simd = dst.clone();
        normal_over_row(&mut simd, &src, op);
        for (i, (got, (d, s))) in simd.iter().zip(dst.iter().zip(&src)).enumerate() {
            let want = if s[3] != 0 {
                normal_over(*d, *s, op)
            } else {
                *d
            };
            assert_eq!(
                got.map(f32::to_bits),
                want.map(f32::to_bits),
                "pixel {i}, op {op}: {s:?} over {d:?}"
            );
        }
    }
}

/// Run `f` for every tile key on all cores (each thread with its own
/// `TILE × TILE` scratch buffer, which the caller initializes before use);
/// results in the order of `keys`. Threads
/// take the next tile as they finish one, since tiles differ a lot in cost.
/// Spawning scoped threads per call costs about 0.2–0.3 ms for 4–6 threads
/// (measured 2026-12), a few percent of a multi-tile refresh, so a
/// persistent pool was judged not worth its machinery.
pub(crate) fn par_tiles<T: Send>(
    keys: &[TileKey],
    f: impl Fn(TileKey, &mut [Px]) -> T + Sync,
) -> Vec<T> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let config = crate::parallelism::snapshot();
    let threads = config.workers().min(keys.len());
    if threads <= 1 {
        let mut buf = Scratch::take(TILE * TILE);
        return keys.iter().map(|&k| f(k, &mut buf)).collect();
    }
    let next = AtomicUsize::new(0);
    let mut parts: Vec<Vec<(usize, T)>> = Vec::new();
    config.scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                let (next, f) = (&next, &f);
                scope.spawn(move || {
                    let mut buf = Scratch::take(TILE * TILE);
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&k) = keys.get(i) else { break };
                        done.push((i, f(k, &mut buf)));
                    }
                    done
                })
            })
            .collect();
        for w in workers {
            match w.join() {
                Ok(d) => parts.push(d),
                // a panicking tile is a bug: let it surface on this thread
                Err(e) => std::panic::resume_unwind(e),
            }
        }
    });
    let mut all: Vec<(usize, T)> = parts.into_iter().flatten().collect();
    all.sort_unstable_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, t)| t).collect()
}

fn check_raster(l: &Layer) -> Result<()> {
    match l.kind() {
        LayerKind::Raster => Ok(()),
        LayerKind::Folder => Err(folder_error(l.id)),
        LayerKind::Vector if l.symm.is_some() => Err(Error::Invalid(format!(
            "layer {} is an editable symmetry ruler: use set_symmetry_ruler to change its geometry",
            l.id
        ))),
        LayerKind::Vector if l.grid.is_some() => Err(Error::Invalid(format!(
            "layer {} is a perspective grid: guides have no pixels to paint, filter, move or transform",
            l.id
        ))),
        LayerKind::Vector if l.text.is_some() => Err(Error::Invalid(format!(
            "layer {} is a text layer: use set_text or MovePixels; rasterize it before painting, filtering or transforming",
            l.id
        ))),
        LayerKind::Vector if l.linework.is_some() => Err(Error::Invalid(format!(
            "layer {} is a pen (linework) or shape layer: brushes, fills, filters and pixel moves need a raster layer; draw on a pen layer with pen_stroke / pen_path",
            l.id
        ))),
        LayerKind::Vector => Err(Error::Invalid(format!(
            "layer {} is a {:?} layer: sumi keeps it but cannot edit it yet",
            l.id,
            l.foreign.as_ref().map(|f| f.kind)
        ))),
    }
}

fn folder_error(id: LayerId) -> Error {
    Error::Invalid(format!(
        "layer {id} is a folder: it has no pixels of its own (paint on a layer inside it)"
    ))
}

fn not_folder_error(id: LayerId) -> Error {
    Error::Invalid(format!("layer {id} is not a folder"))
}

/// A stroke that is still being drawn, shown on `layer` without changing
/// the document: `tiles` replace the layer's pixel tiles with the same keys
/// (a stroke on the pixels), `mask` replaces tiles of the layer's mask (a
/// stroke on the mask). See [`crate::StrokeBuilder::preview`].
pub struct StrokePreview<'a> {
    pub layer: LayerId,
    pub tiles: &'a HashMap<TileKey, Tile>,
    pub mask: &'a HashMap<TileKey, Box<[f32]>>,
}

/// What a render needs besides the layers.
struct Rcx<'a> {
    preview: Option<&'a StrokePreview<'a>>,
    /// How layer paper changes paint (the document's 效果颜色, as
    /// `texture::fx_of`).
    fx: u8,
    /// Canvas size (layer effects repeat the canvas edge outwards).
    size: (i32, i32),
    /// While a stroke is drawn: composites kept around its layer.
    cache: Option<&'a cache::TileCache<'a>>,
    /// The pixels of the tile being composited (row-major indices into
    /// `TILE × TILE`): the whole tile, or one strip of it. Every buffer
    /// and source slice covers just these.
    span: std::ops::Range<usize>,
    /// Water fringe maps already worked out for this tile (a fringe needs
    /// the pixels around it, so its map is made for the whole tile once
    /// and each strip takes its part).
    fringe: Option<&'a FringeMemo>,
}

/// Fringe maps of one tile's layers, made on first use.
pub(super) type FringeMemo = std::cell::RefCell<Vec<(LayerId, Arc<Vec<i32>>)>>;

impl<'a> Rcx<'a> {
    fn preview_for(&self, id: LayerId) -> Option<&'a StrokePreview<'a>> {
        self.preview.filter(|p| p.layer == id)
    }
}

/// A raster layer's pixel tile at `key`, with the stroke preview.
fn pixel_tile<'a>(layer: &'a Layer, key: TileKey, cx: &Rcx<'a>) -> Option<&'a Tile> {
    if layer.grid.is_some() || layer.symm.is_some() {
        return None;
    }
    cx.preview_for(layer.id)
        .and_then(|p| p.tiles.get(&key))
        .or_else(|| layer.tiles.get(&key))
}

/// Whether two layer lists are composited the same way apart from their
/// pixels and mask values; `each` gets every pair of layers. Folders are
/// included: they have no pixels, but a mask of their own whose values can
/// change while everything inside stays the same.
fn same_layers(new: &[Layer], old: &[Layer], each: &mut impl FnMut(&Layer, &Layer)) -> bool {
    new.len() == old.len()
        && new.iter().zip(old).all(|(a, b)| {
            same_look(a, b)
                && match (&a.children, &b.children) {
                    (Some(inside), Some(old_inside)) => {
                        each(a, b);
                        same_layers(inside, old_inside, each)
                    }
                    (None, None) => {
                        each(a, b);
                        true
                    }
                    _ => false,
                }
        })
}

/// The settings of a layer that the compositor reads (not its pixels).
fn same_look(a: &Layer, b: &Layer) -> bool {
    // Listed field by field, so a new setting has to be sorted in here.
    let crate::layer::LayerProps {
        name: _,
        opacity,
        visible,
        blend,
        clipping,
        pass_through,
        locks: _,
        selection_source: _,
        open: _,
        paper,
        fringe,
        binary,
    } = &a.props;
    let p = &b.props;
    let mask = |l: &Layer| l.mask.as_ref().map(|m| (m.enabled, m.flags));
    a.id == b.id
        && *opacity == p.opacity
        && *visible == p.visible
        && *blend == p.blend
        && *clipping == p.clipping
        && *pass_through == p.pass_through
        && *paper == p.paper
        && *fringe == p.fringe
        && *binary == p.binary
        && a.linework.is_some() == b.linework.is_some()
        && a.text.is_some() == b.text.is_some()
        && a.foreign.is_some() == b.foreign.is_some()
        && mask(a) == mask(b)
}

/// Tiles of one layer whose pixels or mask values differ.
fn changed_tiles(new: &Layer, old: &Layer) -> HashSet<TileKey> {
    let mut keys: HashSet<TileKey> = new
        .tiles
        .iter()
        .filter(|(k, t)| old.tiles.get(k).is_none_or(|o| !t.shares_pixels(o)))
        .map(|(k, _)| *k)
        .collect();
    keys.extend(old.tiles.keys().filter(|k| !new.tiles.contains_key(k)));
    if let (Some(a), Some(b)) = (&new.mask, &old.mask) {
        let (a, b) = (&a.hide.tiles, &b.hide.tiles);
        keys.extend(
            a.iter()
                .filter(|(k, t)| b.get(k).is_none_or(|o| o[..] != t[..]))
                .map(|(k, _)| *k),
        );
        keys.extend(b.keys().filter(|k| !a.contains_key(k)));
    }
    keys
}

fn mask_tile<'a>(layer: &'a Layer, key: TileKey, cx: &Rcx<'a>) -> Option<&'a [f32]> {
    let m = layer.active_mask()?;
    cx.preview_for(layer.id)
        .and_then(|p| p.mask.get(&key))
        .map(|t| &t[..])
        .or_else(|| m.hide.tile(key))
}

/// The layer (or a visible layer inside the folder) has pixels at `key`.
fn touches(layer: &Layer, key: TileKey, cx: &Rcx<'_>) -> bool {
    match &layer.children {
        Some(children) => children
            .iter()
            .any(|c| c.props.visible && touches(c, key, cx)),
        None => pixel_tile(layer, key, cx).is_some(),
    }
}

/// A `TILE × TILE` working buffer from a pool shared by all threads:
/// compositing needs one per masked, clipped, papered or folder layer and
/// tile, and allocating (and zeroing) a megabyte each time showed in the
/// profiles. The pool is not per thread because `par_tiles` starts new
/// threads for every refresh: a per-thread pool died with them, and the
/// Windows heap hands blocks this large straight back to the system, so
/// every refresh paid for fresh pages again (a 4-tile stroke refresh on
/// 50 layers: 9.5 → 7 ms with the shared pool, 2026-11-21).
struct Scratch(Vec<Px>);

/// Buffers kept: enough for every worker with a few nested folders.
const SCRATCH_KEPT: usize = 48;

static SCRATCH: std::sync::Mutex<Vec<Vec<Px>>> = std::sync::Mutex::new(Vec::new());

impl Scratch {
    /// A buffer of `len` pixels (a tile or a strip of one) with
    /// unspecified content (the caller writes every pixel).
    fn take(len: usize) -> Scratch {
        let mut v = SCRATCH
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(TILE * TILE));
        v.resize(len, [0.0; 4]);
        Scratch(v)
    }

    fn zeroed(len: usize) -> Scratch {
        let mut s = Scratch::take(len);
        s.0.fill([0.0; 4]);
        s
    }

    fn copy_of(px: &[Px]) -> Scratch {
        let mut s = Scratch::take(px.len());
        s.0.copy_from_slice(px);
        s
    }
}

impl std::ops::Deref for Scratch {
    type Target = [Px];
    fn deref(&self) -> &[Px] {
        &self.0
    }
}

impl std::ops::DerefMut for Scratch {
    fn deref_mut(&mut self) -> &mut [Px] {
        &mut self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let v = std::mem::take(&mut self.0);
        let mut p = SCRATCH.lock().unwrap_or_else(|e| e.into_inner());
        if p.len() < SCRATCH_KEPT {
            p.push(v);
        }
    }
}

/// How much of a pass-through folder's content shows at pixel `i`: its
/// opacity × (1 − mask). The shader does the same (`composite.wgsl`, op 9).
#[inline]
fn pass_through_share(opacity: f32, mask: Option<&[f32]>, i: usize) -> f32 {
    match mask {
        Some(m) if m[i] > 0.0 => opacity * (1.0 - m[i].min(1.0)),
        _ => opacity,
    }
}

/// A layer's or folder's pixels at `key` with its mask applied.
fn layer_source(layer: &Layer, key: TileKey, cx: &Rcx<'_>) -> Option<Scratch> {
    if layer.grid.is_some() || layer.symm.is_some() {
        return None;
    }
    let mut buf = layer_content(layer, key, cx)?;
    apply_effects(layer, key, cx, &mut buf);
    if let Some(m) = mask_tile(layer, key, cx) {
        for (px, &v) in buf.iter_mut().zip(&m[cx.span.clone()]) {
            if v > 0.0 {
                let k = 1.0 - v.min(1.0);
                *px = px.map(|c| c * k);
            }
        }
    }
    Some(buf)
}

/// A layer's effects and paper on its content at `key` (before the mask).
fn apply_effects(layer: &Layer, key: TileKey, cx: &Rcx<'_>, buf: &mut [Px]) {
    // Apply the layer effect before the paper (GrazySAI docs/25).
    if !layer.is_folder() {
        if let Some(f) = &layer.props.fringe
            && f.strength > 0
        {
            let r = i32::from(f.width.clamp(1, 15));
            let map = fringe_map_of(layer, key, cx, r);
            crate::layer_fx::apply_fringe(buf, &map[cx.span.clone()], r, f.strength, cx.fx);
        }
        if let Some(b) = &layer.props.binary {
            crate::layer_fx::apply_binary(buf, b.threshold);
        }
    }
    // Every kind of layer shows its paper here, pen, shape and text layers
    // too, so rasterizing one does not change how it looks.
    // 应用到钢笔线 comes on top: it also thins pen lines as they are drawn.
    if let Some(paper) = &layer.props.paper
        && paper.strength > 0
        && let Some(vals) = paper_tile(&paper.name, paper.scale, key)
    {
        crate::texture::apply(buf, &vals[cx.span.clone()], paper.strength, cx.fx);
    }
}

/// [`fringe_tile`], made once per tile when the tile is composited in
/// strips.
fn fringe_map_of(layer: &Layer, key: TileKey, cx: &Rcx<'_>, r: i32) -> Arc<Vec<i32>> {
    let Some(memo) = cx.fringe else {
        return Arc::new(fringe_tile(layer, key, cx, r));
    };
    if let Some((_, map)) = memo.borrow().iter().find(|(id, _)| *id == layer.id) {
        return map.clone();
    }
    let map = Arc::new(fringe_tile(layer, key, cx, r));
    memo.borrow_mut().push((layer.id, map.clone()));
    map
}

/// The water fringe map of a layer over one tile: its opacity around the
/// tile (the 3 × 3 neighbouring tiles, with the in-progress stroke), the
/// canvas edge repeated outwards as SAI does.
fn fringe_tile(layer: &Layer, key: TileKey, cx: &Rcx<'_>, r: i32) -> Vec<i32> {
    let t = TILE as i32;
    let mut around: [[Option<&Tile>; 3]; 3] = [[None; 3]; 3];
    for (dy, row) in around.iter_mut().enumerate() {
        for (dx, slot) in row.iter_mut().enumerate() {
            *slot = pixel_tile(layer, (key.0 + dx as i32 - 1, key.1 + dy as i32 - 1), cx);
        }
    }
    let (w, h) = cx.size;
    let (x0, y0) = (key.0 * t, key.1 * t);
    let alpha = |x: i32, y: i32| -> i32 {
        let (x, y) = (x.clamp(0, w - 1), y.clamp(0, h - 1));
        let (tx, ty) = (x.div_euclid(t) - key.0 + 1, y.div_euclid(t) - key.1 + 1);
        if !(0..3).contains(&tx) || !(0..3).contains(&ty) {
            return 0;
        }
        around[ty as usize][tx as usize].map_or(0, |tile| {
            let i = (y.rem_euclid(t) * t + x.rem_euclid(t)) as usize;
            (tile.at(i)[3] * 16384.0).round() as i32
        })
    };
    crate::layer_fx::fringe_map(alpha, x0, y0, TILE, TILE, r)
}

/// The layer paper texture's values over one tile (cached: every redraw of
/// a papered layer needs them). `None` when the texture is not found in
/// SAI's asset folders (the layer then shows without paper).
fn paper_tile(name: &str, scale: u16, key: TileKey) -> Option<Arc<[u8]>> {
    use std::sync::Mutex;
    type Cache = HashMap<(u64, String, u16, TileKey), Option<Arc<[u8]>>>;
    static CACHE: std::sync::OnceLock<Mutex<Cache>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let id = (crate::texture::generation(), name.to_string(), scale, key);
    if let Some(v) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
        return v.clone();
    }
    let vals = crate::texture::texture(crate::texture::Kind::Paper, name).map(|t| {
        let v: Arc<[u8]> = crate::texture::sample(
            &t,
            scale,
            key.0 * TILE as i32,
            key.1 * TILE as i32,
            TILE,
            TILE,
        )
        .into();
        v
    });
    let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 4096 {
        c.clear();
    }
    c.insert(id, vals.clone());
    vals
}

/// A layer's pixels, or a folder's children composited into a transparent
/// buffer; without the mask.
fn layer_content(layer: &Layer, key: TileKey, cx: &Rcx<'_>) -> Option<Scratch> {
    match &layer.children {
        Some(children) => {
            if !children
                .iter()
                .any(|c| c.props.visible && touches(c, key, cx))
            {
                return None;
            }
            let mut buf = Scratch::zeroed(cx.span.len());
            render_group(children, key, &mut buf, cx);
            Some(buf)
        }
        None => pixel_tile(layer, key, cx).map(|t| {
            let mut buf = Scratch::take(cx.span.len());
            for (d, s) in buf.iter_mut().zip(&t.raw()[cx.span.clone()]) {
                *d = expand(*s);
            }
            buf
        }),
    }
}

/// Composite `layers` (bottom to top) onto `backdrop` (one tile).
fn render_group(layers: &[Layer], key: TileKey, backdrop: &mut [Px], cx: &Rcx<'_>) {
    if let Some(c) = cx.cache
        && let Some(level) = c.stroke.level_of(layers)
    {
        cache::render_level(c, level, layers, key, backdrop, cx);
        return;
    }
    render_layers(layers, key, backdrop, cx);
}

/// Pixels per strip when several plain layers go onto a backdrop together
/// (16 rows: 64 KiB of backdrop stays in the core's L2 cache while every
/// layer of the run is blended onto it).
pub(super) const STRIP: usize = TILE * 16;

/// Plain raster layers in a row, waiting to go onto the backdrop.
type Run<'a> = Vec<(&'a Tile, crate::blend::BlendMode, f32)>;

/// Blend a run of plain layers onto `backdrop`, strip by strip: each pixel
/// gets the same operations in the same order as layer by layer over the
/// whole tile, so the result is identical, but the backdrop is read from
/// memory once per run instead of once per layer (the composite was
/// memory-bound: 1 MiB of backdrop per tile and layer).
fn flush_run(run: &mut Run<'_>, backdrop: &mut [Px], span: &std::ops::Range<usize>) {
    let blend = |dst: &mut [Px], src: &[crate::tile::Px16], mode, op| {
        if mode == crate::blend::BlendMode::Normal {
            // the common case: the same arithmetic as `composite` for
            // Normal, so the result is identical
            normal_over_row(dst, src, op);
        } else {
            crate::blend::composite_row_px16(mode, dst, src, op);
        }
    };
    if let [(tile, mode, op)] = run[..] {
        blend(backdrop, &tile.raw()[span.clone()], mode, op);
    } else if run.len() > 1 {
        for start in (0..backdrop.len()).step_by(STRIP) {
            let end = (start + STRIP).min(backdrop.len());
            let dst = &mut backdrop[start..end];
            for &(tile, mode, op) in run.iter() {
                blend(
                    dst,
                    &tile.raw()[span.start + start..span.start + end],
                    mode,
                    op,
                );
            }
        }
    }
    run.clear();
}

/// [`render_group`] without looking at the stroke cache.
fn render_layers(layers: &[Layer], key: TileKey, backdrop: &mut [Px], cx: &Rcx<'_>) {
    let mut run: Run<'_> = Vec::new();
    for (i, end) in cache::groups(layers, 0) {
        let base = &layers[i];
        let clips = &layers[i + 1..end];
        if !base.props.visible || base.props.opacity <= 0.0 {
            continue;
        }
        if base.is_folder() && base.props.pass_through {
            if !touches(base, key, cx) {
                continue;
            }
            flush_run(&mut run, backdrop, &cx.span);
            let mut inner = Scratch::copy_of(backdrop);
            render_group(base.children(), key, &mut inner, cx);
            let opacity = base.props.opacity.clamp(0.0, 1.0);
            let mask = mask_tile(base, key, cx).map(|m| &m[cx.span.clone()]);
            for (i, (dst, src)) in backdrop.iter_mut().zip(inner.iter()).enumerate() {
                let k = pass_through_share(opacity, mask, i);
                for c in 0..4 {
                    dst[c] += (src[c] - dst[c]) * k;
                }
            }
            continue;
        }
        let op = base.props.opacity;
        let mode = base.props.blend;
        // a plain raster layer: straight from its tile
        if clips.is_empty()
            && !base.is_folder()
            && base.props.paper.is_none()
            && base.props.fringe.is_none()
            && base.props.binary.is_none()
            && mask_tile(base, key, cx).is_none()
        {
            if let Some(tile) = pixel_tile(base, key, cx) {
                run.push((tile, mode, op));
            }
            continue;
        }
        let Some(src) = group_source(base, clips, key, cx) else {
            continue;
        };
        flush_run(&mut run, backdrop, &cx.span);
        crate::blend::composite_row(mode, backdrop, &src, op);
    }
    flush_run(&mut run, backdrop, &cx.span);
}

/// A layer's (or folder's) pixels at `key` with its mask and its clipping
/// layers applied: what goes onto the backdrop with the base's blend mode.
fn group_source(base: &Layer, clips: &[Layer], key: TileKey, cx: &Rcx<'_>) -> Option<Scratch> {
    let mut src = layer_source(base, key, cx)?;
    for clip in clips
        .iter()
        .filter(|c| c.props.visible && c.props.opacity > 0.0)
    {
        let Some(top) = layer_source(clip, key, cx) else {
            continue;
        };
        for (b, t) in src.iter_mut().zip(top.iter()) {
            if b[3] <= 0.0 || t[3] <= 0.0 {
                continue;
            }
            // the base's color taken as opaque; its alpha is kept
            let a = b[3];
            let opaque = [b[0] / a, b[1] / a, b[2] / a, 1.0];
            let mixed = composite(clip.props.blend, opaque, *t, clip.props.opacity);
            *b = [mixed[0] * a, mixed[1] * a, mixed[2] * a, a];
        }
    }
    Some(src)
}

/// Premultiplied float pixel to straight RGBA8.
pub fn unpremultiply_u8(p: Px) -> [u8; 4] {
    let a = p[3].clamp(0.0, 1.0);
    if a <= 0.0 {
        return [0, 0, 0, 0];
    }
    let q = |v: f32| ((v / a).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    [q(p[0]), q(p[1]), q(p[2]), (a * 255.0 + 0.5) as u8]
}

mod cache;
mod display;
pub use cache::{MAP_OFFSET, MAP_SCALE, StrokeCache, premultiplied_u8};
mod program;
pub use program::{
    EffectSettings, Effected, KeptSource, Op, PROGRAM_DEPTH, PaperSource, Source, SourceData,
    SourceKind, TileProgram, Unsupported,
};

#[cfg(test)]
mod tests;
