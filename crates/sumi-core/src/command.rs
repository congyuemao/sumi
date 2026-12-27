//! Commands and the editor that applies them with undo/redo.
//!
//! Undo uses "revert" records: applying a revert restores an earlier state
//! and returns the revert that undoes *that*, so the same record type moves
//! between the undo and redo stacks.
//!
//! Selection, pixel-moving and canvas commands are implemented in
//! [`ops`], the layer tree (folders) and mask commands in [`tree`]; each is
//! one undo step. Changing the selection is recorded like any other change
//! (the old mask is kept and swapped back on undo), as in GrazySAI and SAI.

mod coalesce;
mod damage;
mod dispatch;
mod editor;
mod execution;
pub use execution::{Author, Execution, HistoryScope, HistoryStep, Progress};
mod locks;
mod metadata;
mod revert;
mod types;

mod effects;
pub(crate) mod ops;
mod pen;
mod prepared;
pub use prepared::{Prepared, PreparedStroke, StrokeStart};
mod persgrid;
pub(crate) mod spill;
mod text;
mod tree;

pub use effects::{EffectSource, PreparedEffect, preview_tiles};
pub use spill::{MemorySpill, SpillStore};

pub use editor::{Dirty, Editor, GroupResult, RecordedEdit};
use locks::check_locks;
pub use locks::check_strict_locks;
pub use metadata::Outcome;
use revert::{MaskTiles, Revert, snapshot};
pub use types::{
    Anchor, CanvasSizing, Command, DensityUnit, LengthUnit, PrintSettings, SampleSource,
};

#[cfg(test)]
use crate::blend::BlendMode;
#[cfg(test)]
use crate::brush::{BrushParams, StrokePoint};
#[cfg(test)]
use crate::color::Color;
#[cfg(test)]
use crate::document::Document;
#[cfg(test)]
use crate::gridwarp::GridWarp;
#[cfg(test)]
use crate::layer::{Layer, LayerId, LayerMask, LayerProps, Target};
#[cfg(test)]
use crate::resample::Mode;
#[cfg(test)]
use crate::selection::{Combine, Mask};
#[cfg(test)]
use crate::tile::{Tile, TileKey};
#[cfg(test)]
use std::sync::Arc;

pub use crate::selection::FillMode;
pub use tree::MaskInit;

#[cfg(test)]
mod edit_tests;

#[cfg(test)]
mod effects_tests;

#[cfg(test)]
mod tree_tests;

#[cfg(test)]
mod layer_tests;

#[cfg(test)]
mod spill_tests;

#[cfg(test)]
mod text_tests;

#[cfg(test)]
mod persgrid_tests;

#[cfg(test)]
mod canvas_tests;
