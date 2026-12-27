//! Edits that belong to one document: applying a command to its editor, its
//! recovery journal, its layer checks and its pending previews. They work on
//! any [`DocState`], the active one or a parked one, and cannot reach the
//! window; the `App` methods of the same names add the window's part (the
//! status bar, MCP, text editing, preferences).

use super::docs::DocState;
use super::*;
use crate::i18n::tr;

/// The layers that may become active when `layer` disappears, best first:
/// its own layers (a dissolved folder leaves them in its place), then the
/// next layers below it in the same folder, those above it, the folder
/// itself, and the same again around that folder. Someone who deletes a
/// layer goes on working where it was; jumping to the top of the document
/// would put the next stroke on, say, the line art.
pub(super) fn successors(doc: &Document, layer: LayerId) -> Vec<LayerId> {
    let mut out = Vec::new();
    if let Ok(children) = doc.siblings(Some(layer)) {
        out.extend(children.iter().rev().map(|l| l.id));
    }
    let mut current = Some(layer);
    while let Some(id) = current {
        let Ok(loc) = doc.location(id) else { break };
        let Ok(siblings) = doc.siblings(loc.parent) else {
            break;
        };
        // siblings are listed bottom to top
        let (below, above) = siblings.split_at(loc.index);
        out.extend(below.iter().rev().map(|l| l.id));
        out.extend(above.iter().skip(1).map(|l| l.id));
        out.extend(loc.parent);
        current = loc.parent;
    }
    out
}

impl DocState {
    /// Apply `cmd` to this document's editor: one undo step (merged with the
    /// previous one when `key` matches), the display caches, the journal and
    /// the active layer. Returns the outcome, and the text for the status
    /// bar (the error, or a journal write warning).
    pub(super) fn apply_command(
        &mut self,
        cmd: Command,
        key: Option<u64>,
        prepared: Option<sumi_core::command::Prepared>,
    ) -> (Option<Outcome>, Option<String>) {
        let journalled = self.session.is_some().then(|| cmd.clone());
        // a change of only a layer's opacity or blend mode keeps what the
        // canvas composited below and above that layer
        let props = match &cmd {
            Command::SetLayer {
                layer,
                name: None,
                visible: None,
                clipping: None,
                pass_through: None,
                locks: None,
                selection_source: None,
                ..
            } => key.map(|k| (*layer, k)),
            _ => None,
        };
        let before = self.editor.state_id();
        let successors = successors(self.editor.document(), self.active_layer);
        let result = match (key, prepared) {
            (Some(k), _) => self.editor.apply_merging(cmd, k),
            (None, Some(p)) => self.editor.apply_prepared(cmd, p),
            (None, None) => self.editor.apply(cmd),
        };
        match props {
            Some((layer, k)) if result.is_ok() => {
                let after = self.editor.state_id();
                self.tiles
                    .layer_props_changed(self.editor.document(), layer, k, before, after);
            }
            _ => self.tiles.forget_props_change(),
        }
        match result {
            Ok(o) => {
                let warning = journalled.and_then(|mut cmd| {
                    // The name follows the interface language of now, a later
                    // replay may run in another one: record the name itself.
                    if let Outcome::LayerAdded { layer } = o
                        && let Ok(added) = self.editor.document().layer(layer)
                    {
                        cmd.resolve_name(&added.props.name);
                    }
                    let batch = self.editor.undo_step().map(|s| s.batch);
                    self.journal(Entry::Apply {
                        cmd,
                        merge: key,
                        author: Default::default(),
                        batch,
                    })
                });
                self.fix_active_layer(&successors);
                (Some(o), warning)
            }
            Err(e) => (None, Some(format!("⚠ {}", crate::i18n::error_text(&e)))),
        }
    }

    /// Note a change in the journal. A write error stops the journal and
    /// returns the warning for the status bar. An undo to before the
    /// recording began is the session's business: it keeps such entries back
    /// until a checkpoint holds their result (`Session::checkpoint_due`).
    pub(super) fn journal(&mut self, e: Entry) -> Option<String> {
        if !self.session_record {
            return None;
        }
        let s = self.session.as_mut()?;
        let err = s.record(&e).err()?;
        self.session = None;
        let warning = crate::i18n::trf(
            "⚠ 写入恢复记录失败：{error}",
            &[("error", &crate::i18n::error_text(&err))],
        );
        self.record_problem = Some(warning.clone());
        Some(warning)
    }

    /// Wait for the undo history on disk, then close the recovery session
    /// (deleting it when it was not recording). Returns a spill error.
    pub(super) fn close_session(&mut self) -> Option<String> {
        let spill = self.editor.take_spill_warning();
        if let Some(s) = self.session.take() {
            let dir = s.dir().to_path_buf();
            s.close();
            if !self.session_record {
                // The spill handle may still be open on exit; prune removes
                // any empty remainder next time, after that handle is closed.
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        spill
    }

    /// Keep the active layer pointing at a layer that exists: when it is
    /// gone, the first of `successors` (see [`successors`], taken before the
    /// change) that is still there, else the topmost raster layer.
    pub(super) fn fix_active_layer(&mut self, successors: &[LayerId]) {
        let doc = self.editor.document();
        if doc.layer(self.active_layer).is_err() {
            self.active_layer = successors
                .iter()
                .copied()
                .find(|&id| doc.layer(id).is_ok())
                .unwrap_or_else(|| top_raster(doc));
            self.edit_mask = false;
        }
        self.multi.retain(|&id| doc.layer(id).is_ok());
    }

    /// Take the pending free transform; its preview tiles need redrawing.
    pub(super) fn take_transform(&mut self) -> Option<Transform> {
        let t = self.transform.take()?;
        if let Some(p) = &t.preview {
            self.stale_tiles.extend(p.touched.iter().copied());
        }
        Some(t)
    }

    /// The layer and every folder above it are visible (locks not considered).
    pub(super) fn layer_shown(&self, layer: LayerId) -> bool {
        let doc = self.editor.document();
        let mut current = Some(layer);
        while let Some(id) = current {
            let (Ok(l), Ok(loc)) = (doc.layer(id), doc.location(id)) else {
                return false;
            };
            if !l.props.visible {
                return false;
            }
            current = loc.parent;
        }
        true
    }

    /// Visibility is inherited from folders and from a clipping group's base.
    /// `allow_hidden` (the preference) only relaxes visibility; locks still
    /// apply.
    pub(super) fn adjustment_problem(
        &self,
        layer: LayerId,
        position: bool,
        cutting: bool,
        allow_hidden: bool,
    ) -> Option<&'static str> {
        self.check_layer_edit(layer, position, cutting, allow_hidden, || {
            tr("⚠ 图层或其父文件夹已隐藏，请先显示或启用允许调整不可见图层")
        })
    }

    pub(super) fn layer_edit_problem(
        &self,
        layer: LayerId,
        position: bool,
        cutting: bool,
        allow_hidden: bool,
    ) -> Option<&'static str> {
        self.check_layer_edit(layer, position, cutting, allow_hidden, || {
            tr("⚠ 图层或其父文件夹已隐藏")
        })
    }

    /// Why a layer made above `layer` could not be drawn on: the folders
    /// around it. `layer` itself may be hidden or locked.
    pub(super) fn new_layer_problem(&self, layer: LayerId) -> Option<&'static str> {
        let parent = self.editor.document().location(layer).ok()?.parent?;
        self.layer_edit_problem(parent, false, false, false)
    }

    fn check_layer_edit(
        &self,
        layer: LayerId,
        position: bool,
        cutting: bool,
        allow_hidden: bool,
        hidden_warning: impl FnOnce() -> &'static str,
    ) -> Option<&'static str> {
        let doc = self.editor.document();
        let mut current = Some(layer);
        while let Some(id) = current {
            let Ok(l) = doc.layer(id) else {
                return Some(tr("⚠ 没有当前图层"));
            };
            let locks = l.props.locks;
            if locks.all || (position && locks.position) || (!position && locks.paint) {
                return Some(tr("⚠ 图层或其父文件夹已锁定此操作"));
            }
            if id == layer && cutting && locks.alpha {
                return Some(tr("⚠ 当前图层已锁定不透明度，不能剪切"));
            }
            let loc = doc.location(id).ok()?;
            if !allow_hidden {
                if !l.props.visible {
                    return Some(hidden_warning());
                }
                if l.props.clipping
                    && let Ok(sibs) = doc.siblings(loc.parent)
                    && let Some(base) = sibs[..loc.index].iter().rev().find(|l| !l.props.clipping)
                    && base.takes_clips()
                    && !base.props.visible
                {
                    return Some(tr("⚠ 剪贴蒙版的基础图层已隐藏"));
                }
            }
            current = loc.parent;
        }
        None
    }

    /// Why `cmd` may not change its layer (locks, hidden layers; hidden
    /// layers pass for adjustments when `allow_hidden`).
    pub(super) fn command_adjustment_problem(
        &self,
        cmd: &Command,
        allow_hidden: bool,
    ) -> Option<&'static str> {
        // The rules AI clients also get: resampling needs the painting lock
        // open, a layer locked against editing cannot be merged away.
        if sumi_core::command::check_strict_locks(self.editor.document(), cmd).is_err() {
            return Some(tr("⚠ 图层或其父文件夹已锁定此操作"));
        }
        match cmd {
            Command::EditPenGeometry { layer, .. }
            | Command::EditPenPressure { layer, .. }
            | Command::SetPenPath { layer, .. } => {
                self.layer_edit_problem(*layer, false, false, false)
            }
            Command::MovePixels { layer, .. }
            | Command::TransformLayer { layer, .. }
            | Command::WarpLayer { layer, .. }
            | Command::GridWarpLayer { layer, .. }
            | Command::MovePenPaths { layer, .. } => {
                self.adjustment_problem(*layer, true, false, allow_hidden)
            }
            // flip and rotate: the painting lock
            Command::FlipLayer { layer, .. }
            | Command::RotateLayer90 { layer, .. }
            | Command::RasterizeLayer { layer }
            | Command::AdjustHueSaturation { layer, .. }
            | Command::AdjustBrightnessContrast { layer, .. }
            | Command::LuminanceToOpacity { layer } => {
                self.adjustment_problem(*layer, false, false, allow_hidden)
            }
            // as for the brush: nobody can see what these do to a hidden
            // layer
            Command::BucketFill { layer, .. }
            | Command::AddFigure { layer, .. }
            | Command::AddFigurePath { layer, .. }
            | Command::DeletePenPaths { layer, .. }
            | Command::Fill {
                layer,
                target: Target::Pixels,
                ..
            }
            | Command::Clear {
                layer,
                target: Target::Pixels,
            } => self
                .layer_edit_problem(*layer, false, false, false)
                .or_else(|| {
                    // with its opacity locked, clearing could change nothing
                    let locked = matches!(cmd, Command::Clear { .. })
                        && (self.editor.document().layer(*layer))
                            .is_ok_and(|l| l.props.locks.alpha);
                    locked.then(|| tr("⚠ 图层或其父文件夹已锁定此操作"))
                }),
            // 锁定编辑, on it, in it or around it, also protects from deletion
            Command::DeleteLayer { layer } => {
                let doc = self.editor.document();
                let mut locked =
                    (doc.layer(*layer)).is_ok_and(|l| l.walk().iter().any(|l| l.props.locks.all));
                let mut current = doc.location(*layer).ok().and_then(|l| l.parent);
                while let Some(id) = current {
                    locked |= doc.layer(id).is_ok_and(|l| l.props.locks.all);
                    current = doc.location(id).ok().and_then(|l| l.parent);
                }
                locked.then(|| tr("⚠ 图层或其父文件夹已锁定此操作"))
            }
            // the locks protect the layer's pixels, not its mask
            Command::Fill {
                layer,
                target: Target::Mask,
                ..
            }
            | Command::Clear {
                layer,
                target: Target::Mask,
            } if !self.layer_shown(*layer) => Some(tr("⚠ 图层或其父文件夹已隐藏")),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a, folder f (b, c), d — from bottom to top.
    fn tree() -> (DocState, [LayerId; 5]) {
        let mut doc = DocState::new(Editor::new(Document::new(8, 8, None).unwrap()));
        let a = doc.active_layer;
        let mut add = |cmd| match doc.editor.apply(cmd).unwrap() {
            Outcome::LayerAdded { layer } => layer,
            o => panic!("{o:?}"),
        };
        let raster = |above, parent| Command::AddLayer {
            name: None,
            above,
            parent,
        };
        let f = add(Command::AddFolder {
            name: None,
            above: Some(a),
            parent: None,
            pass_through: false,
        });
        let b = add(raster(None, Some(f)));
        let c = add(raster(Some(b), Some(f)));
        let d = add(raster(Some(f), None));
        (doc, [a, b, c, f, d])
    }

    fn delete(doc: &mut DocState, layer: LayerId) -> LayerId {
        doc.active_layer = layer;
        let (done, why) = doc.apply_command(Command::DeleteLayer { layer }, None, None);
        assert!(done.is_some(), "{why:?}");
        doc.active_layer
    }

    #[test]
    fn deleting_a_layer_keeps_the_place_in_the_stack() {
        let (mut doc, [a, b, c, f, d]) = tree();
        assert_eq!(delete(&mut doc, c), b, "the one below");
        assert_eq!(delete(&mut doc, b), f, "the emptied folder");
        assert_eq!(delete(&mut doc, a), f, "nothing below: the one above");
        assert_eq!(delete(&mut doc, f), d);
    }

    #[test]
    fn a_dissolved_folder_leaves_its_top_layer_active() {
        let (mut doc, [_, _, c, f, _]) = tree();
        doc.active_layer = f;
        doc.apply_command(Command::Ungroup { folder: f }, None, None);
        assert_eq!(doc.active_layer, c);
    }

    #[test]
    fn a_new_layer_only_cares_about_the_folders_around_it() {
        let (mut doc, [a, b, _, f, _]) = tree();
        let hide = |layer, visible| Command::SetLayer {
            layer,
            name: None,
            opacity: None,
            visible: Some(visible),
            blend: None,
            clipping: None,
            pass_through: None,
            locks: None,
            selection_source: None,
        };
        doc.editor.apply(hide(a, false)).unwrap();
        doc.editor.apply(hide(b, false)).unwrap();
        assert!(doc.new_layer_problem(a).is_none());
        assert!(doc.new_layer_problem(b).is_none());
        doc.editor.apply(hide(f, false)).unwrap();
        assert!(doc.new_layer_problem(b).is_some(), "in a hidden folder");
        assert!(doc.new_layer_problem(f).is_none(), "beside the folder");
    }

    /// Bucket, fill, clear and shapes refuse a hidden or locked layer, also
    /// when it is the folder around it; the mask only has to be visible.
    #[test]
    fn unseen_and_locked_layers_are_not_filled_or_cleared() {
        let (mut doc, [_, b, _, f, _]) = tree();
        let set = |visible, locks| Command::SetLayer {
            layer: f,
            name: None,
            opacity: None,
            visible: Some(visible),
            blend: None,
            clipping: None,
            pass_through: None,
            locks: Some(locks),
            selection_source: None,
        };
        let clear = |target| Command::Clear { layer: b, target };
        let fill = Command::Fill {
            layer: b,
            color: Color::BLACK,
            opacity: 1.0,
            target: Target::Pixels,
        };
        let open = sumi_core::layer::Locks::default();
        let locked = sumi_core::layer::Locks {
            paint: true,
            ..open
        };
        for (visible, locks, pixels, mask) in [
            (true, open, true, true),
            (false, open, false, false),
            (true, locked, false, true),
        ] {
            doc.editor.apply(set(visible, locks)).unwrap();
            let allowed = |cmd: &Command| doc.command_adjustment_problem(cmd, false).is_none();
            assert_eq!(allowed(&fill), pixels);
            assert_eq!(allowed(&clear(Target::Pixels)), pixels);
            assert_eq!(allowed(&clear(Target::Mask)), mask);
        }
    }
}
