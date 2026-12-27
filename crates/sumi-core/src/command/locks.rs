//! Layer lock validation for commands.

use super::Command;
use crate::document::Document;
use crate::error::{Error, Result};
use crate::layer::Target;
use crate::linework::geometry::{GeometryEdit, NodeRef};

/// Refuse a command that a layer lock forbids: painting on a layer with
/// `paint` (or `all`) locked, moving or transforming one with `position`
/// (or `all`) locked, and erasing a layer whose opacity is locked (`alpha`:
/// clearing would change nothing). Masks are not locked.
pub(super) fn check_locks(doc: &Document, cmd: &Command) -> Result<()> {
    use Command as C;
    let (layer, paint) = match cmd {
        C::Stroke {
            layer,
            target: Target::Pixels,
            ..
        }
        | C::Fill {
            layer,
            target: Target::Pixels,
            ..
        }
        | C::Clear {
            layer,
            target: Target::Pixels,
        }
        | C::BucketFill { layer, .. }
        | C::AdjustHueSaturation { layer, .. }
        | C::AdjustBrightnessContrast { layer, .. }
        | C::GaussianBlur { layer, .. }
        | C::LuminanceToOpacity { layer }
        | C::Outline { layer, .. }
        | C::Gradient { layer, .. }
        | C::ApplyMask { layer }
        | C::PenStroke { layer, .. }
        | C::AddFigurePath { layer, .. }
        | C::AddFigure { layer, .. }
        | C::PenPath { layer, .. }
        | C::DeletePenPaths { layer, .. }
        | C::ErasePenLines { layer, .. }
        | C::SetPenStyle { layer, .. }
        | C::SetText { layer, .. }
        | C::SetSymmetryRuler { layer, .. }
        | C::SetPerspectiveRuler { layer, .. }
        | C::SetGrid { layer, .. }
        | C::EditPenPressure { layer, .. }
        | C::SetPenPath { layer, .. }
        | C::RasterizeLayer { layer } => (*layer, true),
        // As in SAI 2, layer flips and rotations check the painting lock, and the
        // move tool checks the position lock.
        C::FlipLayer { layer, .. } | C::RotateLayer90 { layer, .. } => (*layer, true),
        // Materializing symmetry checks the full layer lock, including inherited
        // locks, independently of the painting and position locks.
        C::MaterializeSymmetry { layer, .. } => return check_removal_locks(doc, *layer),
        C::EditPenGeometry {
            layer,
            edit:
                GeometryEdit::Transform {
                    nodes,
                    matrix: [1., 0., dx, 0., 1., dy],
                },
        } if *dx != 0. || *dy != 0. => return check_node_translation(doc, *layer, nodes),
        C::MovePenPaths { layer, .. }
        | C::EditPenGeometry {
            layer,
            edit: GeometryEdit::MoveShape { .. },
        } => (*layer, false),
        C::EditPenGeometry { layer, .. } => (*layer, true),
        C::MovePixels { layer, .. }
        | C::TransformLayer { layer, .. }
        | C::WarpLayer { layer, .. }
        | C::GridWarpLayer { layer, .. } => (*layer, false),
        C::MergeDown { layer, keep_upper } => {
            check_removal_locks(doc, *layer)?;
            if *keep_upper {
                check_locks(
                    doc,
                    &C::Clear {
                        layer: *layer,
                        target: Target::Pixels,
                    },
                )?;
            }
            // the layer below receives the paint
            let loc = doc.location(*layer)?;
            match loc.index.checked_sub(1) {
                Some(i) => (doc.siblings(loc.parent)?[i].id, true),
                None => return Ok(()),
            }
        }
        C::MergeClippingGroup { layer } => {
            let loc = doc.location(*layer)?;
            for clip in doc.siblings(loc.parent)?[loc.index + 1..]
                .iter()
                .take_while(|l| l.props.clipping)
            {
                check_removal_locks(doc, clip.id)?;
            }
            (*layer, true)
        }
        _ => return Ok(()),
    };
    check_layer(doc, layer, paint)?;
    // Editing text or a perspective grid counts as painting; moving either
    // one is a position change as well.
    let moves = match cmd {
        C::SetText { x, y, .. } => doc
            .layer(layer)
            .ok()
            .and_then(|l| l.text.as_ref())
            .is_some_and(|t| {
                x.is_some_and(|x| x != t.origin[0]) || y.is_some_and(|y| y != t.origin[1])
            }),
        C::SetSymmetryRuler { ruler, .. } => doc
            .layer(layer)?
            .symm
            .as_deref()
            .is_some_and(|r| r.center != ruler.center || r.angle != ruler.angle),
        C::SetPerspectiveRuler { ruler, .. } => doc.layer(layer)?.pers.as_ref().is_some_and(|r| {
            r.offset != ruler.offset
                || r.angle != ruler.angle
                || r.controls != ruler.controls
                || r.shear != ruler.shear
        }),
        C::SetGrid { grid, .. } => doc
            .layer(layer)
            .ok()
            .and_then(|l| l.grid.as_ref())
            .is_some_and(|g| {
                g.offset != grid.offset
                    || g.angle != grid.angle
                    || g.corners != grid.corners
                    || g.anchor != grid.anchor
                    || g.red != grid.red
                    || g.red_finite != grid.red_finite
            }),
        _ => false,
    };
    if moves {
        check_layer(doc, layer, false)?;
    }
    let Ok(l) = doc.layer(layer) else {
        return Ok(()); // the command reports the missing layer
    };
    let k = l.props.locks;
    if k.alpha && matches!(cmd, C::Clear { .. }) {
        return Err(Error::Invalid(format!(
            "layer {layer} \"{}\" has its opacity locked: clearing would change nothing",
            l.props.name
        )));
    }
    Ok(())
}

/// Locks that only new commands have to respect ([`Editor::strict_locks`]).
/// They were added after recordings existed in which such commands went
/// through; refusing them there would lose the steps after them.
///
/// Resampling a layer changes its pixels, so it needs the painting lock open
/// and not only the position lock. A layer locked against editing cannot be
/// removed. Turning luminance into opacity cannot work while the opacity is
/// locked: only the colors would change, to solid black.
pub fn check_strict_locks(doc: &Document, cmd: &Command) -> Result<()> {
    use Command as C;
    match cmd {
        C::TransformLayer { layer, .. }
        | C::WarpLayer { layer, .. }
        | C::GridWarpLayer { layer, .. } => check_layer(doc, *layer, true),
        // Moving a selected part leaves a hole; moving a whole layer does not
        // change its pixels.
        C::MovePixels { layer, .. }
            if !doc.selection().is_empty() && doc.layer(*layer).is_ok_and(|l| l.is_raster()) =>
        {
            check_layer(doc, *layer, true)
        }
        C::DeleteLayer { layer } | C::MergeFolder { folder: layer } => {
            check_removal_locks(doc, *layer)
        }
        C::LuminanceToOpacity { layer } if doc.layer(*layer).is_ok_and(|l| l.props.locks.alpha) => {
            Err(Error::Invalid(format!(
                "layer {layer} has its opacity locked (unlock it first)"
            )))
        }
        _ => Ok(()),
    }
}

/// A node translation can move complete figures and reshape partial ones in one edit.
fn check_node_translation(doc: &Document, layer: crate::LayerId, nodes: &[NodeRef]) -> Result<()> {
    let Some(work) = &doc.layer(layer)?.linework else {
        return check_layer(doc, layer, true);
    };
    let mut selected = std::collections::BTreeMap::<u32, std::collections::BTreeSet<usize>>::new();
    for n in nodes {
        selected.entry(n.path).or_default().insert(n.node);
    }
    let mut moves = false;
    let mut reshapes = false;
    for shape in &work.shapes {
        if shape.paths.iter().any(|p| selected.contains_key(&p.id)) {
            let whole = shape.paths.iter().all(|p| {
                selected.get(&p.id).is_some_and(|indices| {
                    indices.len() == p.points.len()
                        && indices.last().is_none_or(|&i| i < p.points.len())
                })
            });
            moves |= whole;
            reshapes |= !whole;
        }
    }
    if moves {
        check_layer(doc, layer, false)?;
    }
    if reshapes || !moves {
        check_layer(doc, layer, true)?;
    }
    Ok(())
}

/// The paint (`paint`) or position lock of a layer and of its folders.
pub(super) fn check_layer(doc: &Document, layer: crate::LayerId, paint: bool) -> Result<()> {
    let mut ancestor = doc.location(layer).ok().and_then(|loc| loc.parent);
    while let Some(id) = ancestor {
        let locks = doc.layer(id)?.props.locks;
        if locks.all || (paint && locks.paint) || (!paint && locks.position) {
            return Err(Error::Invalid(format!(
                "parent layer {id} is locked against this operation"
            )));
        }
        ancestor = doc.location(id)?.parent;
    }
    let Ok(l) = doc.layer(layer) else {
        return Ok(()); // the command reports the missing layer
    };
    let k = l.props.locks;
    if paint && (k.paint || k.all) {
        return Err(Error::Invalid(format!(
            "layer {layer} \"{}\" is locked against painting (unlock it first)",
            l.props.name
        )));
    }
    if !paint && (k.position || k.all) {
        return Err(Error::Invalid(format!(
            "layer {layer} \"{}\" is locked in position (unlock it first)",
            l.props.name
        )));
    }
    Ok(())
}

/// Merge removes its source: check all-locks before changing any pixels.
fn check_removal_locks(doc: &Document, layer: crate::LayerId) -> Result<()> {
    for l in doc.layer(layer)?.walk() {
        if l.props.locks.all {
            return Err(Error::Invalid(format!("layer {} is locked", l.id)));
        }
    }
    let mut parent = doc.location(layer)?.parent;
    while let Some(id) = parent {
        if doc.layer(id)?.props.locks.all {
            return Err(Error::Invalid(format!("parent layer {id} is locked")));
        }
        parent = doc.location(id)?.parent;
    }
    Ok(())
}
