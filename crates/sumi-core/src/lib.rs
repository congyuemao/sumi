//! sumi-core: the GUI-free heart of sumi.
//!
//! Everything a painting session does is expressed as a serializable
//! [`Command`] applied to an [`Editor`]. The GUI, the undo history and the MCP
//! server all go through that one path, so an agent and a person drawing by
//! hand produce exactly the same document changes.
//!
//! Pixels are stored premultiplied, in sRGB (no linearization, like most 2D
//! paint programs), in sparse 256×256 tiles.

pub mod blend;
pub mod brush;
pub mod canvas_ops;
pub mod color;
pub mod command;
pub mod crashlog;
pub mod dab;
pub mod dirs;
pub mod document;
pub mod error;
pub mod geometry;
mod grain;
pub mod gridwarp;
pub mod io;
pub mod layer;
pub mod layer_fx;
pub mod linework;
pub mod mix;
pub mod names;
pub mod notice;
pub mod outline;
pub mod parallelism;
pub mod persgrid;
pub mod persruler;
pub mod presets;
pub mod resample;
pub mod ruler;
pub mod saitool;
pub mod scatter;
pub mod selection;
pub mod stabilizer;
pub mod stroke;
pub mod symmetry;
pub mod symmruler;
pub mod text;
pub mod texture;
pub mod tile;
pub mod transform;

pub use blend::BlendMode;
pub use brush::{BrushParams, StrokePoint, ToolKind};
pub use color::{CanvasBackground, Color};
pub use command::{
    Anchor, Command, Dirty, Editor, FillMode, GroupResult, MaskInit, MemorySpill, Outcome,
    SampleSource, SpillStore, preview_tiles,
};
pub use document::{
    DEFAULT_RESOLUTION, DocFileExtra, Document, EffectColor, StrokeCache, StrokePreview,
};
pub use error::{Error, Result};
pub use layer::{
    BinaryColor, FileExtra, Foreign, Fringe, Layer, LayerId, LayerInfo, LayerKind, LayerMask,
    Locks, PaperTexture, RawBlock, Target, VectorKind,
};
pub use notice::Notice;
pub use stroke::StrokeBuilder;
pub use tile::TILE;
