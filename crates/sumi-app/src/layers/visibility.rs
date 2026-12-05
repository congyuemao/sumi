//! Visibility targets are document-scoped app state: no unknown SAI bits are written.
use super::{set_layer, with};
use crate::app::App;
use std::collections::HashSet;
use sumi_core::{Command, LayerId, LayerKind};

#[derive(Default)]
pub struct Visibility {
    pub marked: HashSet<LayerId>,
    pub(crate) alone: Option<(LayerId, Vec<(LayerId, bool)>)>,
}

impl App {
    pub fn visibility_folder(&self, id: LayerId) -> Option<LayerId> {
        self.doc
            .editor
            .document()
            .layer_infos()
            .iter()
            .find(|i| i.id == id)
            .and_then(|i| {
                if i.kind == LayerKind::Folder {
                    Some(id)
                } else {
                    i.parent
                }
            })
    }

    pub fn mark_visibility(&mut self, id: LayerId) {
        if let Some(folder) = self.visibility_folder(id)
            && !self.doc.visibility.marked.remove(&folder)
        {
            self.doc.visibility.marked.insert(folder);
        }
    }

    pub fn marked_visibility_folder(&self) -> Option<LayerId> {
        let infos = self.doc.editor.document().layer_infos();
        let mut next = self.visibility_folder(self.doc.active_layer);
        while let Some(id) = next {
            if self.doc.visibility.marked.contains(&id) {
                return Some(id);
            }
            next = infos.iter().find(|i| i.id == id).and_then(|i| i.parent);
        }
        None
    }

    pub fn toggle_layer_visibility(&mut self, id: LayerId) {
        if self.busy() {
            return;
        }
        if let Ok(layer) = self.doc.editor.document().layer(id) {
            let value = !layer.props.visible;
            self.apply(visible_command(id, value));
        }
    }

    pub fn show_layer_alone(&mut self, id: LayerId) {
        if self.busy()
            || !self
                .doc
                .editor
                .document()
                .layer(id)
                .is_ok_and(|l| !l.is_symmetry_ruler())
        {
            return;
        }
        let doc = self.doc.editor.document();
        let before: Vec<_> = doc
            .layer_infos()
            .iter()
            .filter(|i| i.vector != Some(sumi_core::VectorKind::SymmetryRuler))
            .map(|i| (i.id, i.visible))
            .collect();
        let restore = self.doc.visibility.alone.take();
        let values = if let Some((_, saved)) = restore.filter(|(target, _)| *target == id) {
            saved
        } else {
            let values = before
                .iter()
                .map(|&(other, visible)| {
                    (
                        other,
                        if doc.contains(other, id) {
                            true
                        } else {
                            doc.contains(id, other) && visible
                        },
                    )
                })
                .collect();
            self.doc.visibility.alone = Some((id, before.clone()));
            values
        };
        // Every applied batch advances state_id; undo/redo also breaks merging.
        // This stays distinct even after replaying a saved history in a new
        // process. The high bit separates these keys from sliders and pen edits.
        // Editor chains all reverts, including changes to different layers.
        let key = (1 << 63) | self.doc.editor.state_id();
        for (layer, visible) in values {
            if before.iter().any(|&(i, v)| i == layer && v != visible) {
                self.apply_merging(visible_command(layer, visible), key);
            }
        }
    }
}

fn visible_command(id: LayerId, value: bool) -> Command {
    with(set_layer(id), |c| {
        if let Command::SetLayer { visible, .. } = c {
            *visible = Some(value);
        }
    })
}
