//! Layers: raster layers with sparse tiles, folders with child layers, and
//! layer masks.
//!
//! The model follows GrazySAI (`crates/paint-core/src/layer.rs`, commit
//! 0dece6f: `Layer.children`, `pass_through`, `LayerMask`; MIT License,
//! Copyright (c) 2026 grazyping; see THIRD-PARTY-NOTICES.md): a folder is a
//! layer whose `children` is `Some` (bottom to top), and any layer may carry
//! a mask that says how much of it is hidden.

use std::collections::HashMap;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::blend::BlendMode;
use crate::selection::Mask;
use crate::tile::{Px, TILE, TRANSPARENT, Tile, TileKey, tile_key};

pub type LayerId = u32;

/// The editable, non-pixel properties of a layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LayerProps {
    pub name: String,
    /// 0..=1
    pub opacity: f32,
    pub visible: bool,
    pub blend: BlendMode,
    /// Clipped to the nearest non-clipping layer below in the same folder:
    /// only shows where that layer has paint.
    #[serde(default)]
    pub clipping: bool,
    /// Folders only: "pass through" — the children are composited straight
    /// onto what lies below the folder instead of into their own buffer.
    #[serde(default)]
    pub pass_through: bool,
    /// SAI 2's four layer locks. Kept and saved; not enforced yet.
    #[serde(default)]
    pub locks: Locks,
    /// "Specify as selection source" (指定为选区样本): the magic wand and
    /// bucket sample visible marked raster layers when source is "marked".
    #[serde(default)]
    pub selection_source: bool,
    /// Folders: shown expanded in SAI's layer panel.
    #[serde(default = "yes")]
    pub open: bool,
    /// Paper texture (纸张质感), drawn when the layer is composited.
    #[serde(default)]
    pub paper: Option<PaperTexture>,
    /// The "fringe" layer effect (水彩边界), drawn by `layer_fx`.
    #[serde(default)]
    pub fringe: Option<Fringe>,
    /// The "binary color" layer effect (颜色二值化), drawn by `layer_fx`.
    #[serde(default)]
    pub binary: Option<BinaryColor>,
}

fn yes() -> bool {
    true
}

impl Default for LayerProps {
    fn default() -> Self {
        LayerProps {
            name: String::new(),
            opacity: 1.0,
            visible: true,
            blend: BlendMode::Normal,
            clipping: false,
            pass_through: false,
            locks: Locks::default(),
            selection_source: false,
            open: true,
            paper: None,
            fringe: None,
            binary: None,
        }
    }
}

/// SAI 2's layer locks (`.sai2` layer record byte 53).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Locks {
    /// 锁定透明像素 ("preserve opacity"): painting keeps each pixel's alpha.
    #[serde(default)]
    pub alpha: bool,
    /// 锁定图像像素: the pixels cannot be painted.
    #[serde(default)]
    pub paint: bool,
    /// 锁定位置: the layer cannot be moved or transformed.
    #[serde(default)]
    pub position: bool,
    /// 锁定全部: everything above.
    #[serde(default)]
    pub all: bool,
}

impl Locks {
    /// The lock bits as in `.sai2` (bit 0 alpha, 1 paint, 2 position, 7 all).
    pub fn bits(self) -> u8 {
        u8::from(self.alpha)
            | (u8::from(self.paint) << 1)
            | (u8::from(self.position) << 2)
            | (u8::from(self.all) << 7)
    }

    /// Locks from `.sai2` bits (other bits are ignored).
    pub fn from_bits(b: u8) -> Self {
        Locks {
            alpha: b & 1 != 0,
            paint: b & 2 != 0,
            position: b & 4 != 0,
            all: b & 0x80 != 0,
        }
    }
}

/// A layer's paper texture (`.sai2` nested block `ptex`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PaperTexture {
    /// Texture name in the `papertex` folder without the `.bmp` extension.
    pub name: String,
    /// 0..=100 %
    pub strength: u16,
    /// 10..=500 %
    pub scale: u16,
    /// 应用到钢笔线 (0 or 1): a pen layer's lines also take the paper while
    /// they are drawn. The paper on the finished layer shows either way.
    #[serde(default)]
    pub flag: u16,
}

/// The fringe layer effect (`.sai2` nested block `frng`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Fringe {
    /// The effect kind tag as stored, e.g. `watr` (watercolor edge).
    pub kind: String,
    /// 1..=15
    pub width: u16,
    /// 0..=100
    pub strength: u16,
}

/// The binary color layer effect (`.sai2` nested block `ceff`, kind `cbin`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BinaryColor {
    /// 0..=100
    pub threshold: u32,
    /// The value SAI stores after the threshold (meaning unknown).
    #[serde(default)]
    pub extra: u32,
}

/// A block of file data kept as it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawBlock {
    pub tag: [u8; 4],
    pub data: Arc<[u8]>,
}

/// Vector layer kinds, including editable content and foreign blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VectorKind {
    /// 钢笔图层 (`liwk`)
    Linework,
    /// 形状图层 (`shap`)
    Shape,
    /// 文字图层 (`text`)
    Text,
    /// 透视尺 (`pers`)
    PerspectiveRuler,
    /// 透视网格 (`grid`)
    PerspectiveGrid,
    /// 对称尺 (`symm`)
    SymmetryRuler,
    /// Any other kind tag.
    Other,
}

/// The content of a layer sumi cannot draw or edit (including unreadable
/// vector blocks): its kind tag and the file blocks that hold it, written
/// back unchanged. Such a layer shows nothing in sumi and refuses painting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Foreign {
    pub kind: VectorKind,
    /// The layer kind tag in the `.sai2` layer record.
    pub tag: [u8; 4],
    /// The file's table blocks for this layer (tag + data), in file order.
    pub blocks: Vec<RawBlock>,
}

/// Parts of a layer record from a file that sumi does not understand,
/// written back unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileExtra {
    /// Nested blocks of the layer record with unknown tags.
    pub nested: Vec<RawBlock>,
    /// Table blocks with the layer's id and an unknown tag.
    pub blocks: Vec<RawBlock>,
    /// Unknown bits of record bytes 53 (locks), 54 and 55 (flags).
    pub bits: [u8; 3],
}

/// A layer mask, as in SAI 2: per pixel, how much of the layer is
/// **hidden** (0 = visible, 1 = hidden). The layer's premultiplied pixels
/// are multiplied by `1 − value`. Outside the mask's tiles nothing is
/// hidden.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerMask {
    /// Unknown table blocks owned by this mask in the native file.
    pub blocks: Vec<RawBlock>,
    /// Shared, so copying a document (undo snapshots, background saves, the
    /// AI's live views) does not copy every mask; an edit copies the mask
    /// only while another copy still shares it (`hide_mut`).
    pub hide: Arc<Mask>,
    /// A disabled mask is kept but not applied (sumi's own switch; saved in
    /// `.sai2` as a private nested block that SAI skips).
    pub enabled: bool,
    /// The four flag bytes of the `.sai2` `lmsk` block (meaning unknown;
    /// kept as read, `01 01 01 00` for new masks, as GrazySAI does).
    pub flags: [u8; 4],
}

impl Default for LayerMask {
    fn default() -> Self {
        LayerMask {
            blocks: Vec::new(),
            hide: Arc::new(Mask::new()),
            enabled: true,
            flags: [1, 1, 1, 0],
        }
    }
}

impl LayerMask {
    /// A mask that hides nothing (SAI's "New Layer Mask").
    pub fn new() -> Self {
        Self::default()
    }

    /// The mask's values to change, unshared first if a copy of the
    /// document still holds them.
    pub fn hide_mut(&mut self) -> &mut Mask {
        Arc::make_mut(&mut self.hide)
    }

    /// How much is hidden at a pixel (0..=1).
    pub fn value(&self, x: i32, y: i32) -> f32 {
        self.hide.get(x, y)
    }
}

/// What kind of layer it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    Raster,
    Folder,
    /// Linework, shapes, text or foreign vector content.
    Vector,
}

/// What painting commands change: the layer's pixels or its mask, or the
/// document selection (stroke only).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    #[default]
    Pixels,
    Mask,
    /// Stroke only: paint selection coverage, ignoring the layer and its locks.
    Selection,
}

/// A layer: properties plus sparse tiles (raster layers) or child layers
/// (folders), and an optional mask.
#[derive(Clone, Debug)]
pub struct Layer {
    pub id: LayerId,
    pub props: LayerProps,
    /// Raster pixels or rendered vector content (always empty for a folder).
    pub tiles: HashMap<TileKey, Tile>,
    pub mask: Option<LayerMask>,
    /// `Some` for a folder: its layers, bottom to top.
    pub children: Option<Vec<Layer>>,
    /// Original vector tag and any unmodelled file blocks. Editable perspective
    /// rulers retain a tag here for consumers that skip native guide records.
    pub foreign: Option<Foreign>,
    /// A 钢笔图层 / 形状图层: its vector objects (the tiles hold what they
    /// draw). Shared copy-on-write.
    pub linework: Option<Arc<crate::linework::Linework>>,
    /// Editable text; tiles hold its rendered glyphs.
    pub text: Option<Arc<crate::text::TextLayer>>,
    /// Perspective guides have no raster pixels.
    pub grid: Option<Arc<crate::persgrid::PerspectiveGrid>>,
    pub pers: Option<Arc<crate::persruler::PerspectiveRuler>>,
    pub symm: Option<Arc<crate::symmruler::SymmetryRuler>>,
    /// Unknown parts of the layer's file record.
    pub file_extra: FileExtra,
}

/// What the outside world sees of a layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LayerInfo {
    pub id: LayerId,
    /// The folder this layer is in (`None` = top level).
    pub parent: Option<LayerId>,
    /// Position among its siblings from the bottom (0 = bottom).
    pub index: usize,
    /// Nesting depth (0 = top level).
    pub depth: usize,
    pub kind: LayerKind,
    /// Vector layers: which kind (`None` for raster layers and folders).
    pub vector: Option<VectorKind>,
    /// A 钢笔图层 or 形状图层 sumi draws: its number of paths (`None` for
    /// other layers). Pen layers take `pen_stroke`, `pen_path` and the
    /// other pen commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<usize>,
    /// Plain text of an editable text layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grid: Option<GridInfo>,
    pub name: String,
    pub opacity: f32,
    pub visible: bool,
    pub blend: BlendMode,
    pub clipping: bool,
    /// Folders: pass-through (always false for raster layers).
    pub pass_through: bool,
    pub has_mask: bool,
    /// The mask is applied (false when there is no mask).
    pub mask_enabled: bool,
    pub locks: Locks,
    pub selection_source: bool,
    /// Paper texture name, if the layer has one.
    pub paper: Option<String>,
    /// Layer effects present: `fringe`, `binary`.
    pub effects: Vec<String>,
    /// Number of allocated 256×256 tiles (0 = layer is empty; always 0 for
    /// a folder).
    pub tiles: usize,
    /// Folders: number of direct children (0 for raster layers).
    pub children: usize,
}

/// Layer listing with the editable perspective ruler, when present.
#[derive(Serialize)]
pub struct GuideLayerInfo {
    #[serde(flatten)]
    pub layer: LayerInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pers: Option<PerspectiveRulerInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symm: Option<crate::symmruler::SymmetryRuler>,
}

/// Editable ruler metadata; controls are in canvas pixels, as in MCP input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PerspectiveRulerInfo {
    pub points: u32,
    pub origin: [f64; 2],
    pub angle: f64,
    pub controls: [[f64; 2]; 5],
    pub fixed: [bool; 3],
    pub detect: [u8; 2],
    pub vanishing: [[f64; 3]; 3],
}
impl From<&crate::persruler::PerspectiveRuler> for PerspectiveRulerInfo {
    fn from(r: &crate::persruler::PerspectiveRuler) -> Self {
        use crate::persgrid::Axis::{Blue, Green, Red};
        Self {
            points: r.points,
            origin: r.offset,
            angle: r.angle,
            controls: r.controls.map(|p| r.to_canvas(p)),
            fixed: r.fixed,
            detect: r.detect,
            vanishing: [Green, Blue, Red].map(|a| r.vanishing(a)),
        }
    }
}

impl crate::Document {
    /// Pair the two depth-first traversals without a tree search per layer.
    pub fn guide_layer_infos(&self) -> Vec<GuideLayerInfo> {
        self.layer_infos()
            .into_iter()
            .zip(self.walk())
            .map(|(mut layer, node)| {
                let pers = node.pers.as_deref().map(PerspectiveRulerInfo::from);
                if pers.is_some() {
                    layer.vector = Some(VectorKind::PerspectiveRuler);
                }
                let symm = node.symm.as_deref().cloned();
                GuideLayerInfo { layer, pers, symm }
            })
            .collect()
    }
}

/// Editable guide metadata, with corners in canvas pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GridInfo {
    pub points: u32,
    pub divisions: [u32; 3],
    pub snap: [u8; 2],
    pub corners: [[f64; 2]; 4],
}

impl From<&crate::persgrid::PerspectiveGrid> for GridInfo {
    fn from(g: &crate::persgrid::PerspectiveGrid) -> Self {
        Self {
            points: g.points,
            divisions: g.divisions,
            snap: g.snap,
            corners: g.corners.map(|p| g.to_canvas(p)),
        }
    }
}

impl Layer {
    pub fn new(id: LayerId, name: impl Into<String>) -> Self {
        Layer {
            id,
            props: LayerProps {
                name: name.into(),
                ..LayerProps::default()
            },
            tiles: HashMap::new(),
            mask: None,
            children: None,
            foreign: None,
            linework: None,
            text: None,
            grid: None,
            pers: None,
            symm: None,
            file_extra: FileExtra::default(),
        }
    }

    /// A folder holding `children` (bottom to top).
    pub fn folder(id: LayerId, name: impl Into<String>, children: Vec<Layer>) -> Self {
        Layer {
            children: Some(children),
            ..Layer::new(id, name)
        }
    }

    /// Keep the native record kind for layer metadata and existing non-raster
    /// exporters. The editable object owns the payload; the tag owns no blocks.
    pub fn attach_perspective_ruler(&mut self, ruler: Arc<crate::persruler::PerspectiveRuler>) {
        self.foreign = Some(Foreign {
            kind: VectorKind::PerspectiveRuler,
            tag: *b"pers",
            blocks: Vec::new(),
        });
        self.tiles.clear();
        self.pers = Some(ruler);
    }

    pub fn attach_symmetry_ruler(&mut self, ruler: Arc<crate::symmruler::SymmetryRuler>) {
        self.foreign = Some(Foreign {
            kind: VectorKind::SymmetryRuler,
            tag: *b"symm",
            blocks: Vec::new(),
        });
        self.tiles.clear();
        self.symm = Some(ruler);
    }

    pub fn is_symmetry_ruler(&self) -> bool {
        self.symm.is_some() || self.foreign.as_ref().is_some_and(|f| f.tag == *b"symm")
    }

    /// Includes opaque rulers whose file geometry could not be decoded.
    pub fn is_perspective_ruler(&self) -> bool {
        self.pers.is_some()
            || self
                .foreign
                .as_ref()
                .is_some_and(|f| f.kind == VectorKind::PerspectiveRuler)
    }

    pub fn is_folder(&self) -> bool {
        self.children.is_some()
    }

    pub fn kind(&self) -> LayerKind {
        if self.is_folder() {
            LayerKind::Folder
        } else if self.foreign.is_some()
            || self.linework.is_some()
            || self.text.is_some()
            || self.grid.is_some()
            || self.pers.is_some()
            || self.symm.is_some()
        {
            LayerKind::Vector
        } else {
            LayerKind::Raster
        }
    }

    /// A layer with pixels sumi can paint (not a folder, not a vector layer).
    pub fn is_raster(&self) -> bool {
        self.kind() == LayerKind::Raster
    }

    /// The children of a folder (empty for a raster layer).
    pub fn children(&self) -> &[Layer] {
        self.children.as_deref().unwrap_or(&[])
    }

    /// The clipping layers right above this one are clipped to it. Not when
    /// it is a clipping layer itself, and not when it is a pass-through
    /// folder: that has no picture of its own to clip to, so clipping layers
    /// above it are drawn like ordinary layers.
    ///
    /// Every place that looks for the base of a clipping group asks this, so
    /// that drawing, damage and the window agree.
    pub fn takes_clips(&self) -> bool {
        !self.props.clipping && !(self.is_folder() && self.props.pass_through)
    }

    /// The mask, if the layer has one and it is enabled.
    pub fn active_mask(&self) -> Option<&LayerMask> {
        self.mask.as_ref().filter(|m| m.enabled)
    }

    pub fn pixel(&self, x: i32, y: i32) -> Px {
        let key = tile_key(x, y);
        match self.tiles.get(&key) {
            Some(t) => t.get(
                x.rem_euclid(TILE as i32) as usize,
                y.rem_euclid(TILE as i32) as usize,
            ),
            None => TRANSPARENT,
        }
    }

    /// Set a pixel (rounded to the stored grid), allocating its tile if
    /// needed.
    pub fn set_pixel(&mut self, x: i32, y: i32, p: Px) {
        if self.pers.is_some() || self.symm.is_some() {
            return;
        }
        let tile = self
            .tiles
            .entry(tile_key(x, y))
            .or_insert_with(Tile::transparent);
        tile.set(
            x.rem_euclid(TILE as i32) as usize,
            y.rem_euclid(TILE as i32) as usize,
            p,
        );
    }

    /// Drop tiles that became fully transparent (after erasing, for example).
    pub fn prune(&mut self) {
        self.tiles.retain(|_, t| !t.is_empty());
    }

    /// This layer and everything inside it, depth first (a folder before
    /// its children, children bottom to top).
    pub fn walk(&self) -> Vec<&Layer> {
        let mut out = Vec::new();
        fn go<'a>(l: &'a Layer, out: &mut Vec<&'a Layer>) {
            out.push(l);
            for c in l.children() {
                go(c, out);
            }
        }
        go(self, &mut out);
        out
    }

    /// The largest id in this subtree.
    pub fn max_id(&self) -> LayerId {
        self.walk().iter().map(|l| l.id).max().unwrap_or(self.id)
    }
}
