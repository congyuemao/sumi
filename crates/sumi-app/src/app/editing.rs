//! Command application, undo/redo and layer edits.

use super::*;
use crate::i18n::{tr, trf};

impl App {
    /// Preference integration checks, using a temporary document and no system
    /// clipboard writes. The normal self-test runner reports each result.
    pub(crate) fn selftest_layer_preferences(&mut self) {
        use crate::selftest::check;
        use sumi_core::layer::Locks;
        fn fixture(hidden: bool, parent: bool, locks: Locks) -> Editor {
            let mut doc = Document::new(16, 16, None).unwrap();
            let l = &mut doc.layers[0];
            sumi_core::selection::write_pixels(&mut l.tiles, 2, 2, 1, 1, &[[1.0, 0.0, 0.0, 1.0]]);
            if parent {
                let mut folder =
                    Layer::folder(doc.alloc_id(), "folder", std::mem::take(&mut doc.layers));
                folder.props.visible = !hidden;
                folder.props.locks = locks;
                doc.layers.push(folder);
            } else {
                l.props.visible = !hidden;
                l.props.locks = locks;
            }
            Editor::new(doc)
        }
        let original_editor =
            std::mem::replace(&mut self.editor, fixture(true, false, Locks::default()));
        let original_config = self.ui_cfg.clone();
        let original_active = self.active_layer;
        let original_multi = std::mem::take(&mut self.multi);
        let original_session = self.session.take();
        let original_transform = self.transform.take();
        let original_filter = self.filter.take();
        let original_clip = self.clip.take();
        let original_mask = self.edit_mask;
        let original_status = self.status.clone();
        let original_alone = self.visibility.alone.take();
        let base = self.editor.document().layers[0].id;
        self.active_layer = base;
        self.edit_mask = false;
        self.ui_cfg.allow_hidden_layer_adjustments = false;
        let move_cmd = Command::MovePixels {
            layer: base,
            dx: 1,
            dy: 0,
        };
        check(
            "hidden move refused with preference off",
            self.apply(move_cmd.clone()).is_none(),
            "no change",
        );
        self.cut();
        check(
            "hidden cut leaves clipboard and pixels intact",
            self.clip.is_none()
                && self.editor.document().layer(base).unwrap().pixel(2, 2)[3] == 1.0,
            "preflight runs before copying",
        );
        self.open_filter(filters::FilterKind::HueSaturation);
        check(
            "hidden color dialog refused",
            self.filter.is_none(),
            "visibility checked before preview",
        );
        self.ui_cfg.allow_hidden_layer_adjustments = true;
        let moved = self.apply(move_cmd).is_some()
            && self.editor.document().layer(base).unwrap().pixel(3, 2)[3] == 1.0;
        self.undo();
        check(
            "enabled hidden move is undoable",
            moved && self.editor.document().layer(base).unwrap().pixel(2, 2)[3] == 1.0,
            "visibility remains hidden",
        );
        self.begin_transform(XformKind::Free);
        check(
            "enabled hidden transform opens",
            self.transform.is_some(),
            "hidden content bounds are available",
        );
        self.finish_transform(false);
        self.open_filter(filters::FilterKind::BrightnessContrast);
        check(
            "enabled hidden color dialog opens",
            self.filter.is_some(),
            "valid preview command",
        );
        self.filter = None;
        let adjusted = self
            .apply(Command::AdjustHueSaturation {
                layer: base,
                hue: 120.0,
                saturation: 0.0,
                lightness: 0.0,
                colorize: false,
            })
            .is_some();
        check(
            "enabled hidden color adjustment changes pixels",
            adjusted && self.editor.document().layer(base).unwrap().pixel(2, 2)[1] > 0.9,
            "red becomes green",
        );

        for parent in [false, true] {
            self.editor = fixture(true, parent, Locks::default());
            self.ui_cfg.allow_hidden_layer_adjustments = false;
            let denied = self.movable().is_some();
            self.ui_cfg.allow_hidden_layer_adjustments = true;
            check(
                "hidden layer and folder preference",
                denied && self.movable().is_none(),
                format!("parent={parent}"),
            );
            for locks in [
                Locks {
                    all: true,
                    ..Default::default()
                },
                Locks {
                    position: true,
                    ..Default::default()
                },
            ] {
                self.editor = fixture(true, parent, locks);
                check(
                    "hidden preference retains movement locks",
                    self.movable().is_some()
                        && self
                            .apply(Command::MovePixels {
                                layer: base,
                                dx: 1,
                                dy: 0,
                            })
                            .is_none(),
                    format!("parent={parent}"),
                );
            }
            self.editor = fixture(
                true,
                parent,
                Locks {
                    paint: true,
                    ..Default::default()
                },
            );
            self.cut();
            check(
                "hidden preference retains cut paint locks",
                self.clip.is_none()
                    && self.editor.document().layer(base).unwrap().pixel(2, 2)[3] == 1.0,
                format!("parent={parent}"),
            );
        }
        self.editor = fixture(false, false, Locks::default());
        let Outcome::LayerAdded { layer: pen } = self
            .editor
            .apply(Command::AddPenLayer {
                name: None,
                above: None,
                parent: None,
            })
            .unwrap()
        else {
            unreachable!()
        };
        let mut pen_doc = self.editor.document().clone();
        pen_doc.layer_mut(pen).unwrap().props.visible = false;
        self.editor = Editor::new(pen_doc);
        self.active_layer = pen;
        self.ui_cfg.allow_hidden_layer_adjustments = false;
        let refused = self.apply(Command::RasterizeLayer { layer: pen }).is_none();
        self.ui_cfg.allow_hidden_layer_adjustments = true;
        let rasterized = self.apply(Command::RasterizeLayer { layer: pen }).is_some();
        self.undo();
        check(
            "hidden rasterize follows preference and undo",
            refused
                && rasterized
                && self
                    .editor
                    .document()
                    .layer(pen)
                    .unwrap()
                    .linework
                    .is_some(),
            "vector content restored",
        );

        for keep_clips in [false, true] {
            let mut doc = Document::new(16, 16, None).unwrap();
            let bottom = doc.layers[0].id;
            let middle = doc.alloc_id();
            doc.layers.push(Layer::new(middle, "base"));
            let top = doc.alloc_id();
            let mut clip = Layer::new(top, "clip");
            clip.props.clipping = true;
            doc.layers.push(clip);
            self.editor = Editor::new(doc);
            self.active_layer = middle;
            self.ui_cfg.merge_clipping_without_mask = keep_clips;
            self.merge_down(false);
            let d = self.editor.document();
            let right_layers = if keep_clips {
                d.layer(middle).is_err() && d.layer(top).is_ok() && self.active_layer == bottom
            } else {
                d.layer(middle).is_ok() && d.layer(top).is_err() && self.active_layer == middle
            };
            self.undo();
            check(
                "merge preference selects group or lower layer",
                right_layers && self.editor.document().layers.len() == 3,
                format!("keep clips={keep_clips}; one undo restores all layers"),
            );
        }
        self.editor = original_editor;
        self.ui_cfg = original_config;
        self.active_layer = original_active;
        self.multi = original_multi;
        self.session = original_session;
        self.transform = original_transform;
        self.filter = original_filter;
        self.clip = original_clip;
        self.edit_mask = original_mask;
        self.status = original_status;
        self.visibility.alone = original_alone;
    }

    /// Visibility is inherited from folders and from a clipping group's base.
    /// This preference only relaxes visibility; locks still apply.
    pub(super) fn adjustment_problem(
        &self,
        layer: LayerId,
        position: bool,
        cutting: bool,
    ) -> Option<&'static str> {
        self.check_layer_edit(
            layer,
            position,
            cutting,
            self.ui_cfg.allow_hidden_layer_adjustments,
            || tr("⚠ 图层或其父文件夹已隐藏，请先显示或启用允许调整不可见图层"),
        )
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

    fn command_adjustment_problem(&self, cmd: &Command) -> Option<&'static str> {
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
            | Command::MovePenPaths { layer, .. } => self.adjustment_problem(*layer, true, false),
            // flip and rotate: the painting lock, like SAI
            Command::FlipLayer { layer, .. }
            | Command::RotateLayer90 { layer, .. }
            | Command::RasterizeLayer { layer }
            | Command::AdjustHueSaturation { layer, .. }
            | Command::AdjustBrightnessContrast { layer, .. }
            | Command::LuminanceToOpacity { layer } => {
                self.adjustment_problem(*layer, false, false)
            }
            _ => None,
        }
    }

    /// A gesture on the canvas is in progress (no undo, no tool switch).
    pub(crate) fn busy(&self) -> bool {
        self.mcp_running()
            || self.picking
            || self.brush_size_drag.is_some()
            || self.grad.as_ref().is_some_and(|g| g.dragging)
            || self.guide_drag.is_some()
            || self.grids.drag.is_some()
            || self.text_drag.is_some()
            || self.shape_drag.is_some()
            || self.stroke.is_some()
            || self.pen_dragging()
            || self.zoom_drag.is_some()
            || self.move_drag.is_some()
            || self.sel_drag.as_ref().is_some_and(|d| d.pressed)
            || self.transform.as_ref().is_some_and(|t| t.drag.is_some())
    }

    /// Apply a command and report failures in the status bar.
    pub fn apply(&mut self, cmd: Command) -> Option<Outcome> {
        self.apply_with(cmd, None, None)
    }

    /// Like [`Self::apply`], merging consecutive changes with the same key
    /// into one undo step (slider drags).
    pub fn apply_merging(&mut self, cmd: Command, key: u64) -> Option<Outcome> {
        self.apply_with(cmd, Some(key), None)
    }

    pub(super) fn apply_with(
        &mut self,
        cmd: Command,
        key: Option<u64>,
        prepared: Option<sumi_core::command::PreparedEffect>,
    ) -> Option<Outcome> {
        self.cancel_filter();
        self.finish_text(true);
        if self.mcp_running() {
            return None;
        }
        if let Some(why) = self.command_adjustment_problem(&cmd) {
            self.status = why.into();
            return None;
        }
        // Any other change applies a transform in progress first (as SAI).
        if self.transform.is_some() {
            self.finish_transform(true);
        }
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
                if let Some(cmd) = journalled {
                    self.journal(Entry::Apply {
                        cmd,
                        merge: key,
                        author: Default::default(),
                        batch: self.editor.undo_step().map(|s| s.batch),
                    });
                }
                self.fix_active_layer();
                Some(o)
            }
            Err(e) => {
                self.status = format!("⚠ {}", crate::i18n::error_text(&e));
                None
            }
        }
    }

    pub fn undo(&mut self) {
        self.cancel_filter();
        self.finish_text(true);
        if self.busy() {
            return;
        }
        // Ctrl+Z during a transform cancels it (SAI).
        if self.transform.is_some() {
            self.finish_transform(false);
            return;
        }
        self.sel_drag = None;
        let author = self.editor.undo_step().map(|s| s.author);
        match self.editor.undo() {
            Ok(label) => {
                let label = zh_label(label);
                self.status = if author == Some(sumi_core::command::Author::Agent) {
                    trf("撤销：{label}（AI）", &[("label", &label)])
                } else {
                    trf("撤销：{label}（用户）", &[("label", &label)])
                };
                self.visibility.alone = None;
                self.journal(Entry::Undo);
            }
            Err(e) => self.status = e.to_string(),
        }
        self.fix_active_layer();
    }

    pub fn redo(&mut self) {
        self.cancel_filter();
        self.finish_text(true);
        if self.busy() || self.transform.is_some() {
            return;
        }
        self.sel_drag = None;
        let author = self.editor.redo_step().map(|s| s.author);
        match self.editor.redo() {
            Ok(label) => {
                let label = zh_label(label);
                self.status = if author == Some(sumi_core::command::Author::Agent) {
                    trf("重做：{label}（AI）", &[("label", &label)])
                } else {
                    trf("重做：{label}（用户）", &[("label", &label)])
                };
                self.visibility.alone = None;
                self.journal(Entry::Redo);
            }
            Err(e) => self.status = e.to_string(),
        }
        self.fix_active_layer();
    }

    pub(crate) fn history_batch(&mut self, redo: bool) {
        self.finish_text(true);
        if self.busy() || self.transform.is_some() {
            return;
        }
        let batch = if redo {
            self.editor.redo_step()
        } else {
            self.editor.undo_step()
        }
        .map(|s| s.batch);
        while let Some(step) = if redo {
            self.editor.redo_step()
        } else {
            self.editor.undo_step()
        } {
            if Some(step.batch) != batch {
                break;
            }
            let state = self.editor.state_id();
            if redo {
                self.redo();
            } else {
                self.undo();
            }
            if state == self.editor.state_id() {
                break;
            }
        }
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

    // ---- layers ----

    pub fn flip_layer(&mut self, horizontal: bool) {
        if let Some(why) = self.flippable() {
            self.status = why.into();
            return;
        }
        self.apply(Command::FlipLayer {
            layer: self.active_layer,
            horizontal,
        });
    }

    pub fn rotate_layer(&mut self, clockwise: bool) {
        if let Some(why) = self.flippable() {
            self.status = why.into();
            return;
        }
        self.apply(Command::RotateLayer90 {
            layer: self.active_layer,
            clockwise,
        });
    }

    /// Delete (SAI): clear the active layer's pixels or mask, only the
    /// selected part when there is a selection.
    pub fn clear_layer(&mut self) {
        let target = self.edit_target();
        self.apply(Command::Clear {
            layer: self.active_layer,
            target,
        });
    }

    /// Fill the active layer (or its mask) with the current color.
    pub fn fill_layer(&mut self) {
        let target = self.edit_target();
        self.apply(Command::Fill {
            layer: self.active_layer,
            color: self.color,
            opacity: 1.0,
            target,
        });
    }
}
