//! Edits that belong to one document: applying a command to its editor, its
//! recovery journal, its layer checks and its pending previews. They work on
//! any [`DocState`], the active one or a parked one, and cannot reach the
//! window; the `App` methods of the same names add the window's part (the
//! status bar, MCP, text editing, preferences).

use super::docs::DocState;
use super::*;
use crate::i18n::tr;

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
                let warning = journalled.and_then(|cmd| {
                    let batch = self.editor.undo_step().map(|s| s.batch);
                    self.journal(Entry::Apply {
                        cmd,
                        merge: key,
                        author: Default::default(),
                        batch,
                    })
                });
                self.fix_active_layer();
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

    /// Keep the active layer pointing at a layer that exists.
    pub(super) fn fix_active_layer(&mut self) {
        let doc = self.editor.document();
        if doc.layer(self.active_layer).is_err() {
            self.active_layer = top_raster(doc);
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
            _ => None,
        }
    }
}
