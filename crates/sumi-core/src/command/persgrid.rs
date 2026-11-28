//! Perspective guide edits do not allocate or invalidate raster tiles.
use crate::persruler::PerspectiveRuler;
use crate::symmruler::SymmetryRuler;
use std::sync::Arc;

use super::{Outcome, Revert, tree};
use crate::{Document, Error, LayerId, Result, persgrid::PerspectiveGrid};

fn validate(grid: &PerspectiveGrid) -> Result<()> {
    if !grid.is_valid() {
        return Err(Error::Invalid("perspective grid requires 2 or 3 points, finite numbers, divisions in 1..=100 and a convex nondegenerate footprint".into()));
    }
    Ok(())
}

pub(super) fn add(
    doc: &mut Document,
    name: Option<String>,
    above: Option<LayerId>,
    parent: Option<LayerId>,
    points: u32,
    grid: Option<PerspectiveGrid>,
) -> Result<(Outcome, Revert)> {
    let grid = grid.unwrap_or_else(|| PerspectiveGrid::for_canvas(points, doc.width, doc.height));
    validate(&grid)?;
    if points != grid.points {
        return Err(Error::Invalid(
            "points must match the supplied perspective grid".into(),
        ));
    }
    let (outcome, revert) = tree::add_layer(
        doc,
        Some(name.unwrap_or_else(crate::names::perspective_grid)),
        above,
        parent,
        None,
    )?;
    let mut reverts = vec![revert];
    if let Outcome::LayerAdded { layer } = outcome {
        doc.layer_mut(layer)?.grid = Some(Arc::new(grid));
        // SAI: a new grid becomes the active one.
        reverts.extend(deactivate_others(doc, layer));
    }
    Ok((outcome, Revert::Group(reverts)))
}

/// SAI has one active perspective grid per document (a layer id in the file
/// header); only that grid is drawn and snapped to, and the control where
/// other layers have their eye switches it. sumi keeps this as the grid
/// layer's visibility, so showing one grid hides the others.
pub(super) fn deactivate_others(doc: &mut Document, keep: LayerId) -> Vec<Revert> {
    deactivate_matching(doc, keep, |l| l.grid.is_some())
}

pub(super) fn deactivate_other_rulers(doc: &mut Document, keep: LayerId) -> Vec<Revert> {
    deactivate_matching(doc, keep, crate::Layer::is_perspective_ruler)
}

pub(super) fn deactivate_other_symmetry(doc: &mut Document, keep: LayerId) -> Vec<Revert> {
    deactivate_matching(doc, keep, crate::Layer::is_symmetry_ruler)
}

pub(super) fn add_symmetry(
    doc: &mut Document,
    name: Option<String>,
    above: Option<LayerId>,
    parent: Option<LayerId>,
    ruler: Option<Box<SymmetryRuler>>,
) -> Result<(Outcome, Revert)> {
    let mut ruler = ruler.map(|r| *r).unwrap_or_else(|| {
        SymmetryRuler::new([f64::from(doc.width) * 0.5, f64::from(doc.height) * 0.5])
    });
    if !ruler.is_valid() {
        return Err(Error::Invalid("invalid symmetry ruler parameters".into()));
    }
    ruler.forget_changed_encoding();
    let (out, revert) = tree::add_layer(
        doc,
        Some(name.unwrap_or_else(crate::names::symmetry_ruler)),
        above,
        parent,
        None,
    )?;
    let mut all = vec![revert];
    if let Outcome::LayerAdded { layer } = out {
        doc.layer_mut(layer)?.attach_symmetry_ruler(Arc::new(ruler));
        all.extend(deactivate_other_symmetry(doc, layer));
    }
    Ok((out, Revert::Group(all)))
}

pub(super) fn set_symmetry(
    doc: &mut Document,
    layer: LayerId,
    mut ruler: SymmetryRuler,
) -> Result<Revert> {
    if !ruler.is_valid() {
        return Err(Error::Invalid("invalid symmetry ruler parameters".into()));
    }
    ruler.forget_changed_encoding();
    let l = doc.layer_mut(layer)?;
    if l.symm.is_none() {
        return Err(Error::Invalid(format!(
            "layer {layer} is not an editable symmetry ruler"
        )));
    }
    Ok(Revert::SymmetryRuler {
        layer,
        ruler: l.symm.replace(Arc::new(ruler)),
    })
}

fn deactivate_matching(
    doc: &mut Document,
    keep: LayerId,
    matches: impl Fn(&crate::Layer) -> bool,
) -> Vec<Revert> {
    let ids: Vec<LayerId> = doc
        .walk()
        .iter()
        .filter(|l| l.id != keep && matches(l) && l.props.visible)
        .map(|l| l.id)
        .collect();
    ids.into_iter()
        .filter_map(|layer| {
            let l = doc.layer_mut(layer).ok()?;
            let props = l.props.clone();
            l.props.visible = false;
            Some(Revert::Props { layer, props })
        })
        .collect()
}

pub(super) fn add_ruler(
    doc: &mut Document,
    name: Option<String>,
    above: Option<LayerId>,
    parent: Option<LayerId>,
    points: u32,
    ruler: Option<Box<PerspectiveRuler>>,
) -> Result<(Outcome, Revert)> {
    let r = ruler
        .map(|r| *r)
        .unwrap_or_else(|| PerspectiveRuler::for_canvas(points, doc.width, doc.height));
    if !r.is_valid() || r.points != points {
        return Err(Error::Invalid(
            "perspective ruler requires 1..=3 matching points and finite geometry".into(),
        ));
    }
    let (out, rev) = tree::add_layer(
        doc,
        Some(name.unwrap_or_else(crate::names::perspective_ruler)),
        above,
        parent,
        None,
    )?;
    let mut all = vec![rev];
    if let Outcome::LayerAdded { layer } = out {
        doc.layer_mut(layer)?.attach_perspective_ruler(Arc::new(r));
        all.extend(deactivate_other_rulers(doc, layer));
    }
    Ok((out, Revert::Group(all)))
}

pub(super) fn set_ruler(
    doc: &mut Document,
    layer: LayerId,
    ruler: PerspectiveRuler,
) -> Result<Revert> {
    if !ruler.is_valid() {
        return Err(Error::Invalid("invalid perspective ruler geometry".into()));
    }
    let l = doc.layer_mut(layer)?;
    if l.pers.is_none() {
        return Err(Error::Invalid(format!(
            "layer {layer} is not an editable perspective ruler"
        )));
    }
    Ok(Revert::PerspectiveRuler {
        layer,
        ruler: l.pers.replace(Arc::new(ruler)),
    })
}

pub(super) fn set(doc: &mut Document, layer: LayerId, grid: PerspectiveGrid) -> Result<Revert> {
    validate(&grid)?;
    let l = doc.layer_mut(layer)?;
    if l.grid.is_none() {
        return Err(Error::Invalid(format!(
            "layer {layer} is not an editable perspective grid"
        )));
    }
    Ok(Revert::Grid {
        layer,
        grid: l.grid.replace(Arc::new(grid)),
    })
}
