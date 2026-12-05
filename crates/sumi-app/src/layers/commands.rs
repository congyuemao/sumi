//! Layer mask, grouping, and movement commands.

use crate::app::App;
use sumi_core::{Command, LayerId, LayerInfo, MaskInit, Outcome};

/// Add a mask to the active layer and switch painting to it (SAI).
pub fn add_mask(app: &mut App, init: MaskInit) {
    let layer = app.doc.active_layer;
    if app.apply(Command::AddMask { layer, init }).is_some() {
        app.doc.edit_mask = true;
    }
}

/// 组合: the active layer and its Shift+clicked siblings into a new folder.
pub fn group(app: &mut App, infos: &[LayerInfo]) {
    let active = app.doc.active_layer;
    let Some(me) = infos.iter().find(|i| i.id == active) else {
        return;
    };
    let layers: Vec<LayerId> = infos
        .iter()
        .filter(|i| i.parent == me.parent && (i.id == active || app.doc.multi.contains(&i.id)))
        .map(|i| i.id)
        .collect();
    if let Some(Outcome::LayerAdded { layer }) =
        app.apply(Command::GroupLayers { layers, name: None })
    {
        app.doc.multi.clear();
        app.set_active(layer, false);
    }
}

/// Move the active layer one step up or down the panel's list: past a
/// sibling, into an open folder it passes, or out of its folder at the
/// folder's top / bottom.
pub fn raise_layer(app: &mut App, up: bool) {
    let doc = app.doc.editor.document();
    let id = app.doc.active_layer;
    let Ok(loc) = doc.location(id) else {
        return;
    };
    let Ok(sibs) = doc.siblings(loc.parent) else {
        return;
    };
    let open = |l: &sumi_core::Layer| l.is_folder() && !app.doc.collapsed.contains(&l.id);
    let target = if up {
        if loc.index + 1 < sibs.len() {
            let above = &sibs[loc.index + 1];
            if open(above) {
                Some((Some(above.id), 0))
            } else {
                Some((loc.parent, loc.index + 1))
            }
        } else {
            loc.parent
                .and_then(|p| doc.location(p).ok())
                .map(|pl| (pl.parent, pl.index + 1))
        }
    } else if loc.index > 0 {
        let below = &sibs[loc.index - 1];
        if open(below) {
            Some((Some(below.id), below.children().len()))
        } else {
            Some((loc.parent, loc.index - 1))
        }
    } else {
        loc.parent
            .and_then(|p| doc.location(p).ok())
            .map(|pl| (pl.parent, pl.index))
    };
    if let Some((parent, index)) = target {
        app.apply(Command::MoveLayer {
            layer: id,
            parent,
            index,
        });
    }
}
