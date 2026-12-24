//! Which tiles can look different after a layer was added, removed or moved,
//! or after its mask was replaced or switched.
//!
//! Reporting [`Dirty::All`](super::Dirty) for these is always right but costly:
//! the window composites every visible tile again, and its navigator the whole
//! canvas, on the thread that also has to follow the pen. Adding an empty layer
//! is the most common of these commands and changes no pixel at all.
//!
//! # Why the layer's own tiles are enough
//!
//! Compositing is local: what a layer does to a tile depends only on its
//! content in that same tile. (The one effect that looks across tile edges, the
//! water fringe, reads the layer's *own* pixels, and all of the layer's tiles
//! are reported here.) Where the layer and everything inside it hold no pixels,
//! the picture is the same with it, without it, or with it elsewhere.
//!
//! # The exception: clipping groups
//!
//! Clipping layers belong to the nearest non-clipping sibling below them. A
//! layer put between them, taken away from below them, or even an empty one
//! moved past them changes which layer that is, and so changes pixels where the
//! moved layer has none. As soon as clipping is in play among the siblings, all
//! of their tiles are reported. That is more than needed, but still far less
//! than the canvas on a large picture, and simple enough to be sure of.

use super::Revert;
use crate::document::Document;
use crate::layer::{Layer, LayerId};
use crate::tile::TileKey;
use std::collections::HashSet;

/// Whether the record changes which layers exist or where they are. Inside a
/// group such records cannot be judged one by one, because only the document
/// after the *last* of them is at hand: the caller then redraws everything.
pub(super) fn is_structural(revert: &Revert) -> bool {
    matches!(
        revert,
        Revert::RemoveLayer { .. } | Revert::InsertLayer { .. } | Revert::Move { .. }
    )
}

/// The tiles touched by the change that `revert` undoes. `doc` is the document
/// *after* that change. `None` means it cannot be told: redraw everything.
pub(super) fn layer_change(doc: &Document, revert: &Revert) -> Option<HashSet<TileKey>> {
    let mut keys = HashSet::new();
    match revert {
        // The layer was added: it is in the document now.
        Revert::RemoveLayer { layer } => {
            subtree(doc.layer(*layer).ok()?, &mut keys);
            clipping_siblings(doc, doc.location(*layer).ok()?.parent, false, &mut keys)?;
        }
        // The layer was removed: only the record still holds it.
        Revert::InsertLayer { parent, layer, .. } => {
            subtree(layer, &mut keys);
            clipping_siblings(doc, *parent, layer.props.clipping, &mut keys)?;
        }
        // It has left `parent` and is somewhere else (or elsewhere among the
        // same siblings); both places can have clipping groups.
        Revert::Move { layer, parent, .. } => {
            let moved = doc.layer(*layer).ok()?;
            subtree(moved, &mut keys);
            let clipping = moved.props.clipping;
            clipping_siblings(doc, *parent, clipping, &mut keys)?;
            clipping_siblings(doc, doc.location(*layer).ok()?.parent, clipping, &mut keys)?;
        }
        // A mask only takes away from the layer's (or folder's) own pixels, and
        // what is clipped to the layer shows only inside those.
        Revert::Mask { layer, .. } | Revert::MaskEnabled { layer, .. } => {
            subtree(doc.layer(*layer).ok()?, &mut keys);
        }
        _ => return None,
    }
    Some(keys)
}

/// Add every tile the layer and the layers inside it hold.
fn subtree(layer: &Layer, keys: &mut HashSet<TileKey>) {
    for l in layer.walk() {
        keys.extend(l.tiles.keys().copied());
    }
}

/// Add the tiles of all layers in `parent` if any of them is a clipping layer
/// (or `clipping`: one that just left was), see the module header.
fn clipping_siblings(
    doc: &Document,
    parent: Option<LayerId>,
    clipping: bool,
    keys: &mut HashSet<TileKey>,
) -> Option<()> {
    let siblings = doc.siblings(parent).ok()?;
    if clipping || siblings.iter().any(|l| l.props.clipping) {
        siblings.iter().for_each(|l| subtree(l, keys));
    }
    Some(())
}
