//! The layer tree (folders) and layer mask commands. Each function
//! validates first, so on error the document is unchanged, then changes the
//! document and returns the [`Revert`] that undoes the change.
//!
//! Behaviour follows GrazySAI (`crates/paint-core/src/document.rs`, commit
//! 0dece6f: `insert_layer`, `delete_layer`, `move_layer_to` (no folder into
//! itself), `new_mask`, `apply_mask` (its rounding), `mask_stroke_preview`
//! (a mask stroke moves the mask towards a target value by the stroke's
//! coverage); MIT License, Copyright (c) 2026 grazyping; see
//! THIRD-PARTY-NOTICES.md). Grouping, ungrouping and merging a folder are
//! sumi's own, built from the same insert / remove / move steps.

use crate::symmetry::Symmetry;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{MaskTiles, Outcome, Revert, snapshot};
use crate::brush::{BrushParams, StrokePoint};
use crate::color::Color;
use crate::document::{Document, MAX_DEPTH, MAX_LAYERS};
use crate::error::{Error, Result};
use crate::layer::{Layer, LayerId, LayerMask, LayerProps, Target};
use crate::selection::{Mask, limit};
use crate::stroke::{self, Rendered, color_mask_value};
use crate::tile::{TILE, Tile, TileKey};
use std::collections::HashMap;

/// What a new layer mask starts as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaskInit {
    /// Nothing hidden (SAI's "New Layer Mask").
    #[default]
    RevealAll,
    /// The whole canvas hidden.
    HideAll,
    /// The selection stays visible (partly selected pixels partly), the
    /// rest is hidden. Needs a selection.
    FromSelection,
}

fn invalid(msg: impl Into<String>) -> Error {
    Error::Invalid(msg.into())
}

// ---- primitive steps (also used to undo) ----

/// Remove a layer (with its children); the revert inserts it back.
pub(super) fn remove(doc: &mut Document, id: LayerId) -> Result<Revert> {
    let loc = doc.location(id)?;
    let layer = doc.siblings_mut(loc.parent)?.remove(loc.index);
    Ok(Revert::InsertLayer {
        parent: loc.parent,
        index: loc.index,
        layer: Box::new(layer),
    })
}

/// Insert a layer at `index` of `parent`'s children (clamped to the end).
pub(super) fn insert(
    doc: &mut Document,
    parent: Option<LayerId>,
    index: usize,
    layer: Layer,
) -> Result<Revert> {
    let id = layer.id;
    let sibs = doc.siblings_mut(parent)?;
    sibs.insert(index.min(sibs.len()), layer);
    Ok(Revert::RemoveLayer { layer: id })
}

/// Move a layer to `index` of `parent`'s children (the index it has after
/// the move); the revert moves it back.
pub(super) fn relocate(
    doc: &mut Document,
    id: LayerId,
    parent: Option<LayerId>,
    index: usize,
) -> Result<Revert> {
    if let Some(p) = parent
        && doc.contains(id, p)
    {
        return Err(invalid(format!(
            "cannot move layer {id} into itself or a folder inside it"
        )));
    }
    doc.siblings(parent)?; // the destination exists, before anything moves
    let from = doc.location(id)?;
    let layer = doc.siblings_mut(from.parent)?.remove(from.index);
    let sibs = doc.siblings_mut(parent)?;
    sibs.insert(index.min(sibs.len()), layer);
    Ok(Revert::Move {
        layer: id,
        parent: from.parent,
        index: from.index,
    })
}

/// How many folder levels a layer holds below itself (0 for a raster layer
/// or an empty folder).
fn height(l: &Layer) -> usize {
    l.children()
        .iter()
        .map(|c| 1 + height(c))
        .max()
        .unwrap_or(0)
}

/// Depth a layer gets inside `parent` (0 at the top level).
fn depth_in(doc: &Document, parent: Option<LayerId>) -> Result<usize> {
    Ok(match parent {
        None => 0,
        Some(p) => doc.location(p)?.depth + 1,
    })
}

fn check_depth(depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(invalid(format!(
            "folders can be nested at most {MAX_DEPTH} levels deep (as in SAI)"
        )));
    }
    Ok(())
}

// SAI Error_LayerMaxCount: the selection mask is not part of the layer tree.
fn check_capacity(doc: &Document, added: usize) -> Result<()> {
    if doc.walk().len() + added > MAX_LAYERS {
        return Err(crate::Notice::TooManyLayers { max: MAX_LAYERS }.into());
    }
    Ok(())
}

// ---- layers and folders ----

/// Add a raster layer (`folder: None`) or a folder (`Some(pass_through)`).
pub(super) fn add_layer(
    doc: &mut Document,
    name: Option<String>,
    above: Option<LayerId>,
    parent: Option<LayerId>,
    folder: Option<bool>,
) -> Result<(Outcome, Revert)> {
    check_capacity(doc, 1)?;
    let (parent, index) = match above {
        Some(a) => {
            let loc = doc.location(a)?;
            if let Some(p) = parent
                && loc.parent != Some(p)
            {
                return Err(invalid(format!("layer {a} is not in folder {p}")));
            }
            (loc.parent, loc.index + 1)
        }
        None => (parent, doc.siblings(parent)?.len()),
    };
    check_depth(depth_in(doc, parent)?)?;
    let id = doc.alloc_id();
    let layer = match folder {
        None => Layer::new(id, name.unwrap_or_else(|| crate::names::layer(id))),
        Some(pass_through) => {
            let mut f = Layer::folder(
                id,
                name.unwrap_or_else(|| crate::names::folder(id)),
                Vec::new(),
            );
            f.props.pass_through = pass_through;
            f
        }
    };
    let revert = insert(doc, parent, index, layer)?;
    Ok((Outcome::LayerAdded { layer: id }, revert))
}

pub(super) fn delete_layer(doc: &mut Document, id: LayerId) -> Result<Revert> {
    let l = doc.layer(id)?;
    let inside = l.walk().iter().filter(|l| l.is_raster()).count();
    if inside > 0 && doc.raster_count() == inside {
        return Err(invalid(if l.is_folder() {
            "cannot delete the folder: it holds the only raster layers"
        } else {
            "cannot delete the only raster layer"
        }));
    }
    remove(doc, id)
}

pub(super) fn move_layer(
    doc: &mut Document,
    id: LayerId,
    parent: Option<LayerId>,
    index: usize,
) -> Result<Revert> {
    let from = doc.location(id)?;
    let len = doc.siblings(parent)?.len();
    if let Some(p) = parent
        && doc.contains(id, p)
    {
        return Err(invalid(format!(
            "cannot move layer {id} into itself or a folder inside it"
        )));
    }
    let max = if from.parent == parent { len - 1 } else { len };
    // Counting the layer itself (index = the number of siblings) is the
    // usual way to say "on top": take it as the top.
    let index = if index == max + 1 { max } else { index };
    if index > max {
        return Err(invalid(format!(
            "index {index} is out of range (0..={max} in the destination)"
        )));
    }
    check_depth(depth_in(doc, parent)? + height(doc.layer(id)?))?;
    relocate(doc, id, parent, index)
}

/// Put sibling layers into a new folder where the topmost of them was.
pub(super) fn group_layers(
    doc: &mut Document,
    ids: &[LayerId],
    name: Option<String>,
) -> Result<(Outcome, Revert)> {
    check_capacity(doc, 1)?;
    if ids.is_empty() {
        return Err(invalid("give at least one layer to group"));
    }
    let mut placed = Vec::with_capacity(ids.len());
    for &id in ids {
        if placed.iter().any(|&(i, _)| i == id) {
            return Err(invalid(format!("layer {id} is listed twice")));
        }
        placed.push((id, doc.location(id)?));
    }
    let parent = placed[0].1.parent;
    if placed.iter().any(|(_, l)| l.parent != parent) {
        return Err(invalid(
            "the layers to group must be in the same folder (siblings)",
        ));
    }
    let depth = depth_in(doc, parent)?;
    for &(id, _) in &placed {
        check_depth(depth + 1 + height(doc.layer(id)?))?;
    }
    placed.sort_by_key(|(_, l)| l.index);
    let top = placed.last().map_or(0, |(_, l)| l.index);
    let folder = doc.alloc_id();
    let f = Layer::folder(
        folder,
        name.unwrap_or_else(|| crate::names::folder(folder)),
        Vec::new(),
    );
    let mut steps = vec![insert(doc, parent, top + 1, f)?];
    for (k, &(id, _)) in placed.iter().enumerate() {
        match relocate(doc, id, Some(folder), k) {
            Ok(r) => steps.push(r),
            Err(e) => return Err(rollback(doc, steps, e)),
        }
    }
    Ok((Outcome::LayerAdded { layer: folder }, Revert::Group(steps)))
}

/// Undo steps already taken after a later step failed (should not happen:
/// everything is validated first).
fn rollback(doc: &mut Document, steps: Vec<Revert>, e: Error) -> Error {
    for step in steps.into_iter().rev() {
        let _ = match step {
            Revert::RemoveLayer { layer } => remove(doc, layer).map(drop),
            Revert::Move {
                layer,
                parent,
                index,
            } => relocate(doc, layer, parent, index).map(drop),
            Revert::InsertLayer {
                parent,
                index,
                layer,
            } => insert(doc, parent, index, *layer).map(drop),
            _ => Ok(()),
        };
    }
    e
}

/// Remove a folder, keeping its layers in its place.
pub(super) fn ungroup(doc: &mut Document, folder: LayerId) -> Result<Revert> {
    let f = doc.layer(folder)?;
    if !f.is_folder() {
        return Err(invalid(format!("layer {folder} is not a folder")));
    }
    let children: Vec<LayerId> = f.children().iter().map(|c| c.id).collect();
    let loc = doc.location(folder)?;
    let mut steps = Vec::with_capacity(children.len() + 1);
    // top child first, each right above the folder: the order is kept
    for &id in children.iter().rev() {
        match relocate(doc, id, loc.parent, loc.index + 1) {
            Ok(r) => steps.push(r),
            Err(e) => return Err(rollback(doc, steps, e)),
        }
    }
    match remove(doc, folder) {
        Ok(r) => steps.push(r),
        Err(e) => return Err(rollback(doc, steps, e)),
    }
    Ok(Revert::Group(steps))
}

/// Replace a folder by one raster layer showing its content.
pub(super) fn merge_folder(doc: &mut Document, folder: LayerId) -> Result<Revert> {
    let f = doc.layer(folder)?;
    if !f.is_folder() {
        return Err(invalid(format!("layer {folder} is not a folder")));
    }
    if f.walk()
        .iter()
        .any(|l| l.foreign.is_some() || l.grid.is_some() || l.pers.is_some())
    {
        return Err(invalid(format!(
            "folder {folder} holds unsupported vector or perspective grid layers, which sumi              cannot draw yet: merging would lose them"
        )));
    }
    let mut props = f.props.clone();
    if props.pass_through {
        props.pass_through = false;
        props.blend = crate::blend::BlendMode::Normal;
    }
    let mask = f.mask.clone();
    let tiles = doc.folder_content(folder)?;
    let loc = doc.location(folder)?;
    let merged = Layer {
        id: folder,
        props,
        tiles,
        mask,
        ..Layer::new(folder, "")
    };
    let r1 = remove(doc, folder)?;
    let r2 = insert(doc, loc.parent, loc.index, merged)?;
    Ok(Revert::Group(vec![r1, r2]))
}

// ---- duplicating and merging layers ----

fn holds_foreign(l: &Layer) -> bool {
    l.walk()
        .iter()
        .any(|l| l.foreign.is_some() || l.grid.is_some() || l.pers.is_some())
}

/// Give a layer and everything in it new ids.
fn renumber(doc: &mut Document, l: &mut Layer) {
    l.id = doc.alloc_id();
    if let Some(children) = l.children.as_mut() {
        for c in children {
            renumber(doc, c);
        }
    }
}

/// Copy a layer (or a folder with its layers) right above it.
pub(super) fn duplicate_layer(doc: &mut Document, id: LayerId) -> Result<(Outcome, Revert)> {
    let loc = doc.location(id)?;
    check_capacity(doc, doc.layer(id)?.walk().len())?;
    let mut copy = doc.layer(id)?.clone();
    renumber(doc, &mut copy);
    let new_id = copy.id;
    let active = copy
        .walk()
        .into_iter()
        .find(|l| l.is_perspective_ruler() && l.props.visible)
        .map(|l| l.id);
    let active_symmetry = copy
        .walk()
        .into_iter()
        .find(|l| l.is_symmetry_ruler() && l.props.visible)
        .map(|l| l.id);
    let mut revert = insert(doc, loc.parent, loc.index + 1, copy)?;
    if let Some(id) = active {
        let mut all = vec![revert];
        all.extend(super::persgrid::deactivate_other_rulers(doc, id));
        revert = Revert::Group(all);
    }
    if let Some(id) = active_symmetry {
        let mut all = vec![revert];
        all.extend(super::persgrid::deactivate_other_symmetry(doc, id));
        revert = Revert::Group(all);
    }
    Ok((Outcome::LayerAdded { layer: new_id }, revert))
}

/// A copy of a layer from another document (see
/// [`super::Command::InsertLayerData`]): fresh ids, tiles wholly outside
/// this canvas dropped, inserted above `above` or on top; rulers in it
/// become the active ones as a duplicate's do.
pub(super) fn insert_layer_data(
    doc: &mut Document,
    above: Option<LayerId>,
    data: &[u8],
) -> Result<(Outcome, Revert)> {
    let mut layer = super::spill::decode_layer(data)?;
    check_capacity(doc, layer.walk().len())?;
    let (parent, index) = match above {
        Some(a) => {
            let loc = doc.location(a)?;
            (loc.parent, loc.index + 1)
        }
        None => (None, doc.layers.len()),
    };
    check_depth(depth_in(doc, parent)? + height(&layer))?;
    renumber(doc, &mut layer);
    fn crop(l: &mut Layer, (w, h): (i32, i32)) {
        let t = crate::tile::TILE_I32;
        l.tiles
            .retain(|&(x, y), _| x >= 0 && y >= 0 && x * t < w && y * t < h);
        for c in l.children.iter_mut().flatten() {
            crop(c, (w, h));
        }
    }
    crop(&mut layer, (doc.width as i32, doc.height as i32));
    let new_id = layer.id;
    let active = layer
        .walk()
        .into_iter()
        .find(|l| l.is_perspective_ruler() && l.props.visible)
        .map(|l| l.id);
    let active_symmetry = layer
        .walk()
        .into_iter()
        .find(|l| l.is_symmetry_ruler() && l.props.visible)
        .map(|l| l.id);
    let mut revert = insert(doc, parent, index, layer)?;
    if let Some(id) = active {
        let mut all = vec![revert];
        all.extend(super::persgrid::deactivate_other_rulers(doc, id));
        revert = Revert::Group(all);
    }
    if let Some(id) = active_symmetry {
        let mut all = vec![revert];
        all.extend(super::persgrid::deactivate_other_symmetry(doc, id));
        revert = Revert::Group(all);
    }
    Ok((Outcome::LayerAdded { layer: new_id }, revert))
}

/// Merge a layer onto the raster layer right below it (see
/// [`super::Command::MergeDown`]). The two are composited as they show:
/// the lower layer's pixels at full strength (its own opacity, blend mode,
/// clipping and mask stay its properties), the upper layer with its
/// opacity, blend mode, clipping and mask (shown even if hidden).
pub(super) fn merge_down(doc: &mut Document, id: LayerId, keep_upper: bool) -> Result<Revert> {
    let loc = doc.location(id)?;
    let sibs = doc.siblings(loc.parent)?;
    let Some(below) = loc.index.checked_sub(1) else {
        return Err(invalid(format!(
            "layer {id} has no layer below it in its folder to merge into"
        )));
    };
    let (lower, upper) = (&sibs[below], &sibs[loc.index]);
    if !lower.is_raster() {
        return Err(invalid(format!(
            "the layer below ({}) must be a raster layer to merge into",
            lower.id
        )));
    }
    if holds_foreign(upper) {
        return Err(invalid(format!(
            "layer {id} is or holds an unsupported vector or perspective grid layer, which sumi \
             cannot draw yet: merging would lose it"
        )));
    }
    if keep_upper && !upper.is_raster() {
        return Err(invalid(format!(
            "transfer down needs a raster layer; layer {id} is a folder"
        )));
    }
    let lower_id = lower.id;
    let mut base = lower.clone();
    base.props = LayerProps {
        name: base.props.name,
        ..LayerProps::default()
    };
    base.mask = None;
    let mut top = upper.clone();
    top.props.visible = true;
    // Two clipped siblings share a base further down the stack. Their pixels
    // must be combined without using the lower clipped layer as a new mask.
    // The surviving lower layer keeps its clipping flag and clips once later.
    top.props.clipping &= !lower.props.clipping;
    let content = doc.group_content(&[base, top]);
    let r1 = super::ops::replace_layer_tiles(doc, lower_id, content)?;
    let r2 = if keep_upper {
        super::ops::replace_layer_tiles(doc, id, Default::default())?
    } else {
        remove(doc, id)?
    };
    Ok(Revert::Group(vec![r1, r2]))
}

/// Fold the clipping siblings above a base into it without moving the base.
pub(super) fn merge_clipping_group(doc: &mut Document, id: LayerId) -> Result<Revert> {
    let loc = doc.location(id)?;
    let sibs = doc.siblings(loc.parent)?;
    let base = &sibs[loc.index];
    if !base.is_raster() || base.props.clipping {
        return Err(invalid(
            "merging a clipping group needs a raster base layer",
        ));
    }
    let clips: Vec<_> = sibs[loc.index + 1..]
        .iter()
        .take_while(|l| l.props.clipping)
        .collect();
    if clips.is_empty() {
        return Err(invalid("the layer has no clipping layers to merge"));
    }
    if clips.iter().any(|l| holds_foreign(l)) {
        return Err(invalid("a clipping layer contains unsupported content"));
    }
    let ids: Vec<_> = clips.iter().map(|l| l.id).collect();
    let mut neutral_base = base.clone();
    neutral_base.props = LayerProps::default();
    neutral_base.mask = None;
    let mut group = vec![neutral_base];
    group.extend(clips.into_iter().cloned());
    let content = doc.group_content(&group);
    let mut steps = vec![super::ops::replace_layer_tiles(doc, id, content)?];
    for id in ids.into_iter().rev() {
        steps.push(remove(doc, id)?);
    }
    Ok(Revert::Group(steps))
}

/// See [`super::Command::PasteImage`].
pub(super) fn paste_image(
    doc: &mut Document,
    name: Option<String>,
    above: Option<LayerId>,
    (x, y): (i32, i32),
    (width, height): (u32, u32),
    rgba: &[u8],
) -> Result<(Outcome, Revert)> {
    check_capacity(doc, 1)?;
    let (w, h) = (width as usize, height as usize);
    if w == 0
        || h == 0
        || width > 4 * crate::document::MAX_SIDE
        || height > 4 * crate::document::MAX_SIDE
    {
        return Err(invalid(format!(
            "image size {width}x{height} is not allowed"
        )));
    }
    if rgba.len() != w * h * 4 {
        return Err(invalid(format!(
            "rgba has {} bytes; a {width}x{height} image needs {}",
            rgba.len(),
            w * h * 4
        )));
    }
    let (cw, ch) = (doc.width as i32, doc.height as i32);
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = (
        (x.saturating_add(width as i32)).min(cw),
        (y.saturating_add(height as i32)).min(ch),
    );
    let mut px = Vec::new();
    if x0 < x1 && y0 < y1 {
        let (pw, ph) = ((x1 - x0) as usize, (y1 - y0) as usize);
        px.reserve(pw * ph);
        for row in 0..ph {
            let sy = (y0 - y) as usize + row;
            for col in 0..pw {
                let sx = (x0 - x) as usize + col;
                let o = (sy * w + sx) * 4;
                let a = f32::from(rgba[o + 3]) / 255.0;
                let c = |i: usize| f32::from(rgba[o + i]) / 255.0 * a;
                px.push([c(0), c(1), c(2), a]);
            }
        }
    }
    // where it goes: above `above`, or on top
    let (parent, index) = match above {
        Some(a) => {
            let loc = doc.location(a)?;
            (loc.parent, loc.index + 1)
        }
        None => (None, doc.layers.len()),
    };
    let id = doc.alloc_id();
    let mut layer = Layer::new(id, name.unwrap_or_else(|| crate::names::layer(id)));
    if !px.is_empty() {
        let mut tiles = crate::selection::Tiles::new();
        crate::selection::write_pixels(
            &mut tiles,
            x0,
            y0,
            (x1 - x0) as usize,
            (y1 - y0) as usize,
            &px,
        );
        tiles.retain(|_, t| !t.is_empty());
        layer.tiles = tiles;
    }
    let revert = insert(doc, parent, index, layer)?;
    Ok((Outcome::LayerAdded { layer: id }, revert))
}

/// Merge the visible top-level layers (`flatten == false`) or everything
/// (`flatten == true`, hidden layers are dropped) into one new raster
/// layer.
pub(super) fn merge_all(doc: &mut Document, flatten: bool) -> Result<(Outcome, Revert)> {
    let take: Vec<usize> = doc
        .layers
        .iter()
        .enumerate()
        .filter(|(_, l)| flatten || l.props.visible)
        .map(|(i, _)| i)
        .collect();
    let Some(&lowest) = take.first() else {
        return Err(invalid("no layer is visible: there is nothing to merge"));
    };
    if take.iter().any(|&i| holds_foreign(&doc.layers[i])) {
        return Err(invalid(
            "the document has unsupported vector or perspective grid layers, which sumi cannot \
             draw yet: merging would lose them",
        ));
    }
    let content = doc.group_content(&doc.layers);
    let mut steps = Vec::new();
    for &i in take.iter().rev() {
        let id = doc.layers[i].id;
        steps.push(remove(doc, id)?);
    }
    let new_id = doc.alloc_id();
    let mut merged = Layer::new(new_id, if flatten { "Flattened" } else { "Merged" });
    merged.tiles = content;
    steps.push(insert(doc, None, if flatten { 0 } else { lowest }, merged)?);
    Ok((Outcome::LayerAdded { layer: new_id }, Revert::Group(steps)))
}

// ---- painting on pixels or on the mask ----

fn no_mask(id: LayerId) -> Error {
    invalid(format!("layer {id} has no mask (add one with add_mask)"))
}

/// The layer's mask, or an error.
fn mask_of(doc: &Document, id: LayerId) -> Result<&LayerMask> {
    doc.layer(id)?.mask.as_ref().ok_or_else(|| no_mask(id))
}

fn mask_of_mut(doc: &mut Document, id: LayerId) -> Result<&mut LayerMask> {
    doc.layer_mut(id)?.mask.as_mut().ok_or_else(|| no_mask(id))
}

pub(super) fn stroke(
    doc: &mut Document,
    layer: LayerId,
    brush: &BrushParams,
    points: &[StrokePoint],
    target: Target,
    symmetry: Option<Symmetry>,
) -> Result<Revert> {
    let sel = doc.selection_arc();
    let (w, h) = (doc.width, doc.height);
    match target {
        Target::Selection => {
            let dummy = Layer::new(0, "Selection");
            let Rendered::Mask(painted) = stroke::render_target(
                &dummy,
                brush,
                points,
                (w, h),
                sel.clone(),
                target,
                symmetry,
            )?
            else {
                return Err(invalid("a selection stroke produced pixels"));
            };
            let mut next = (*sel).clone();
            next.tiles.extend(painted);
            next.prune();
            Ok(super::ops::set_selection(doc, next))
        }
        Target::Pixels => {
            let l = doc.raster(layer)?;
            let Rendered::Pixels(painted) =
                stroke::render_target(l, brush, points, (w, h), sel, target, symmetry)?
            else {
                return Err(invalid("a pixel stroke produced a mask"));
            };
            install_stroke(doc, layer, painted)
        }
        Target::Mask => {
            mask_of(doc, layer)?;
            let l = doc.layer(layer)?;
            let Rendered::Mask(painted) =
                stroke::render_target(l, brush, points, (w, h), sel, Target::Mask, symmetry)?
            else {
                return Err(invalid("a mask stroke produced pixels"));
            };
            let hide = mask_of_mut(doc, layer)?.hide_mut();
            let tiles: MaskTiles = painted
                .into_iter()
                .map(|(key, tile)| {
                    let old = if tile.iter().all(|&v| v == 0.0) {
                        hide.tiles.remove(&key)
                    } else {
                        hide.tiles.insert(key, tile)
                    };
                    (key, old)
                })
                .collect();
            Ok(Revert::MaskTiles { layer, tiles })
        }
    }
}

/// Put a pixel stroke's replacement tiles into the layer (empty ones are
/// removed); the revert puts the old tiles back.
pub(super) fn install_stroke(
    doc: &mut Document,
    layer: LayerId,
    painted: HashMap<TileKey, Tile>,
) -> Result<Revert> {
    let l = doc.raster_mut(layer)?;
    let tiles = snapshot(l, painted.keys().copied());
    for (key, tile) in painted {
        if tile.is_empty() {
            l.tiles.remove(&key);
        } else {
            l.tiles.insert(key, tile);
        }
    }
    Ok(Revert::Tiles { layer, tiles })
}

/// Fill the canvas part of a mask (only the selected part, by the selected
/// amount, when there is a selection) towards the value of `color`: black
/// hides, white reveals (see [`crate::stroke::mask_target`]).
pub(super) fn fill_mask(
    doc: &mut Document,
    layer: LayerId,
    color: Color,
    opacity: f32,
) -> Result<Revert> {
    if !(opacity.is_finite() && (0.0..=1.0).contains(&opacity)) {
        return Err(invalid(format!(
            "opacity must be in 0..=1 (a fraction: 50 % = 0.5), got {opacity}"
        )));
    }
    let mask = mask_of(doc, layer)?;
    let target = color_mask_value(color.0.map(u32::from));
    let sel = doc.selection_arc();
    let (tiles_x, tiles_y) = doc.tile_grid();
    let keys: Vec<TileKey> = if opacity == 0.0 {
        Vec::new()
    } else if target == 0.0 {
        mask.hide.tiles.keys().copied().collect()
    } else if sel.tiles.is_empty() {
        super::ops::check_work_area(doc.width, doc.height)?;
        (0..tiles_y)
            .flat_map(|ty| (0..tiles_x).map(move |tx| (tx, ty)))
            .collect()
    } else {
        sel.tiles.keys().copied().collect()
    };
    let keys: Vec<_> = keys
        .into_iter()
        .filter(|&(x, y)| (0..tiles_x).contains(&x) && (0..tiles_y).contains(&y))
        .filter(|k| sel.tiles.is_empty() || sel.tiles.contains_key(k))
        .map(|k| (k, doc.tile_extent(k)))
        .collect();
    let hide = mask_of_mut(doc, layer)?.hide_mut();
    let mut old: MaskTiles = Vec::new();
    for (key, (ew, eh)) in keys {
        let before = hide.tiles.get(&key).cloned();
        let st = sel.limit_tile(key);
        let tile = hide.tile_mut(key);
        for y in 0..eh {
            for x in 0..ew {
                let i = y * TILE + x;
                let a = st.map_or(opacity, |s| limit(opacity, s[i]));
                if a > 0.0 {
                    tile[i] = (tile[i] + (target - tile[i]) * a).clamp(0.0, 1.0);
                }
            }
        }
        if tile.iter().all(|&v| v == 0.0) {
            hide.tiles.remove(&key);
        }
        old.push((key, before));
    }
    Ok(Revert::MaskTiles { layer, tiles: old })
}

/// Reveal the whole layer (or, with a selection, the selected part: a value
/// keeps `1 − amount` of itself).
pub(super) fn clear_mask(doc: &mut Document, layer: LayerId) -> Result<Revert> {
    mask_of(doc, layer)?;
    let sel = doc.selection_arc();
    let m = mask_of_mut(doc, layer)?;
    if sel.tiles.is_empty() {
        let old = std::mem::take(&mut m.hide);
        let tiles = std::sync::Arc::unwrap_or_clone(old)
            .tiles
            .into_iter()
            .map(|(k, t)| (k, Some(t)))
            .collect();
        return Ok(Revert::MaskTiles { layer, tiles });
    }
    let hide = m.hide_mut();
    let keys: Vec<TileKey> = hide
        .tiles
        .keys()
        .filter(|k| sel.tiles.contains_key(k))
        .copied()
        .collect();
    let mut old = Vec::new();
    for key in keys {
        let s = &sel.tiles[&key];
        let Some(tile) = hide.tiles.get_mut(&key) else {
            continue;
        };
        if !tile.iter().zip(s.iter()).any(|(&v, &a)| v > 0.0 && a > 0.0) {
            continue;
        }
        let before = tile.clone();
        for (v, &a) in tile.iter_mut().zip(s.iter()) {
            if a > 0.0 {
                *v *= 1.0 - a;
            }
        }
        if tile.iter().all(|&v| v == 0.0) {
            hide.tiles.remove(&key);
        }
        old.push((key, Some(before)));
    }
    Ok(Revert::MaskTiles { layer, tiles: old })
}

// ---- masks ----

pub(super) fn add_mask(doc: &mut Document, layer: LayerId, init: MaskInit) -> Result<Revert> {
    if doc.layer(layer)?.mask.is_some() {
        return Err(invalid(format!("layer {layer} already has a mask")));
    }
    let (w, h) = (doc.width, doc.height);
    let hide = match init {
        MaskInit::RevealAll => Mask::new(),
        MaskInit::HideAll => {
            super::ops::check_work_area(w, h)?;
            Mask::all(w, h)
        }
        MaskInit::FromSelection => {
            if doc.selection().tiles.is_empty() {
                return Err(invalid("nothing is selected"));
            }
            super::ops::check_work_area(w, h)?;
            doc.selection().inverted(w, h)
        }
    };
    let l = doc.layer_mut(layer)?;
    l.mask = Some(LayerMask {
        hide: std::sync::Arc::new(hide),
        ..LayerMask::new()
    });
    Ok(Revert::Mask { layer, mask: None })
}

pub(super) fn delete_mask(doc: &mut Document, layer: LayerId) -> Result<Revert> {
    mask_of(doc, layer)?;
    let old = doc.layer_mut(layer)?.mask.take();
    Ok(Revert::Mask { layer, mask: old })
}

/// A premultiplied channel times `1 − hidden`, rounded to SAI's 1/16384
/// grid as GrazySAI's "Apply Layer Mask" does
/// (`(c · (0x4000 − h) + 0x2000) >> 14`); exact for values read from a
/// `.sai2` file.
fn apply_hidden(c: f32, hidden: f32) -> f32 {
    const S: f64 = 16384.0;
    let k = S - (f64::from(hidden.clamp(0.0, 1.0)) * S);
    (((f64::from(c) * S) * k + S / 2.0) / S).floor() as f32 / S as f32
}

/// Bake the mask into the pixels (whether or not it is enabled) and remove
/// it.
pub(super) fn apply_mask(doc: &mut Document, layer: LayerId) -> Result<Revert> {
    let l = doc.layer(layer)?;
    if l.is_folder() {
        return Err(invalid(format!(
            "layer {layer} is a folder: its mask cannot be baked into pixels (merge the folder first)"
        )));
    }
    if !l.is_raster() {
        return Err(invalid(format!(
            "layer {layer} is a vector layer sumi cannot edit yet: its mask cannot be baked in"
        )));
    }
    let m = mask_of(doc, layer)?;
    let mut changed = Vec::new();
    for (&key, tile) in &l.tiles {
        let Some(hide) = m.hide.tile(key) else {
            continue;
        };
        if !hide.iter().any(|&v| v > 0.0) {
            continue;
        }
        let mut t = tile.clone();
        t.update(|i, p| {
            let v = hide[i];
            (v > 0.0).then(|| p.map(|c| apply_hidden(c, v)))
        });
        changed.push((key, t));
    }
    changed.sort_unstable_by_key(|(k, _)| *k);
    let l = doc.layer_mut(layer)?;
    let tiles = changed
        .into_iter()
        .map(|(key, t)| {
            let old = if t.is_empty() {
                l.tiles.remove(&key)
            } else {
                l.tiles.insert(key, t)
            };
            (key, old)
        })
        .collect();
    let old_mask = l.mask.take();
    Ok(Revert::Group(vec![
        Revert::Tiles { layer, tiles },
        Revert::Mask {
            layer,
            mask: old_mask,
        },
    ]))
}

pub(super) fn invert_mask(doc: &mut Document, layer: LayerId) -> Result<Revert> {
    let (w, h) = (doc.width, doc.height);
    super::ops::check_work_area(w, h)?;
    let m = mask_of_mut(doc, layer)?;
    let mut next = m.clone();
    next.hide = std::sync::Arc::new(m.hide.inverted(w, h));
    let old = std::mem::replace(m, next);
    Ok(Revert::Mask {
        layer,
        mask: Some(old),
    })
}

pub(super) fn set_mask_enabled(
    doc: &mut Document,
    layer: LayerId,
    enabled: bool,
) -> Result<Revert> {
    let m = mask_of_mut(doc, layer)?;
    let old = std::mem::replace(&mut m.enabled, enabled);
    Ok(Revert::MaskEnabled {
        layer,
        enabled: old,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_rounding_matches_grazysai() {
        // (c · (0x4000 − h) + 0x2000) >> 14 on file values
        for (c, h) in [
            (0x4000u32, 0x2000u32),
            (0x1001, 0x2000),
            (123, 4567),
            (0x4000, 0x4000),
        ] {
            let want = ((c * (0x4000 - h) + 0x2000) >> 14) as f32 / 16384.0;
            let got = apply_hidden(c as f32 / 16384.0, h as f32 / 16384.0);
            assert_eq!(got, want, "{c} {h}");
        }
    }
}
