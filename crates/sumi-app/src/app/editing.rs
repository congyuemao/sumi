//! Command application, undo/redo and layer edits.

use super::*;
use crate::i18n::trf;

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
            std::mem::replace(&mut self.doc.editor, fixture(true, false, Locks::default()));
        let original_config = self.ui_cfg.clone();
        let original_active = self.doc.active_layer;
        let original_multi = std::mem::take(&mut self.doc.multi);
        let original_session = self.doc.session.take();
        let original_transform = self.doc.transform.take();
        let original_filter = self.filter.take();
        let original_clip = self.clip.take();
        let original_mask = self.doc.edit_mask;
        let original_status = self.status.clone();
        let original_alone = self.doc.visibility.alone.take();
        let base = self.doc.editor.document().layers[0].id;
        self.doc.active_layer = base;
        self.doc.edit_mask = false;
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
                && self.doc.editor.document().layer(base).unwrap().pixel(2, 2)[3] == 1.0,
            "preflight runs before copying",
        );
        self.open_filter(filters::FilterKind::HueSaturation);
        check(
            "hidden color dialog refused",
            self.filter.is_none(),
            "visibility checked before preview",
        );
        self.ui_cfg.allow_hidden_layer_adjustments = true;
        self.clear_cut_pixels();
        let doc = self.doc.editor.document();
        let cut = doc.layer(base).unwrap().pixel(2, 2)[3] == 0.0;
        self.undo();
        self.clear_layer();
        check(
            "with the preference on, cutting takes the pixels of a hidden layer and Delete does not",
            cut && self.doc.editor.document().layer(base).unwrap().pixel(2, 2)[3] == 1.0,
            format!("cut {cut}"),
        );
        let moved = self.apply(move_cmd).is_some()
            && self.doc.editor.document().layer(base).unwrap().pixel(3, 2)[3] == 1.0;
        self.undo();
        check(
            "enabled hidden move is undoable",
            moved && self.doc.editor.document().layer(base).unwrap().pixel(2, 2)[3] == 1.0,
            "visibility remains hidden",
        );
        self.begin_transform(XformKind::Free);
        check(
            "enabled hidden transform opens",
            self.doc.transform.is_some(),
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
            adjusted && self.doc.editor.document().layer(base).unwrap().pixel(2, 2)[1] > 0.9,
            "red becomes green",
        );

        for parent in [false, true] {
            self.doc.editor = fixture(true, parent, Locks::default());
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
                self.doc.editor = fixture(true, parent, locks);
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
            self.doc.editor = fixture(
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
                    && self.doc.editor.document().layer(base).unwrap().pixel(2, 2)[3] == 1.0,
                format!("parent={parent}"),
            );
        }
        self.doc.editor = fixture(false, false, Locks::default());
        let Outcome::LayerAdded { layer: pen } = self
            .doc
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
        let mut pen_doc = self.doc.editor.document().clone();
        pen_doc.layer_mut(pen).unwrap().props.visible = false;
        self.doc.editor = Editor::new(pen_doc);
        self.doc.active_layer = pen;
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
                    .doc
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
            self.doc.editor = Editor::new(doc);
            self.doc.active_layer = middle;
            self.ui_cfg.merge_clipping_without_mask = keep_clips;
            self.merge_down(false);
            let d = self.doc.editor.document();
            let right_layers = if keep_clips {
                d.layer(middle).is_err() && d.layer(top).is_ok() && self.doc.active_layer == bottom
            } else {
                d.layer(middle).is_ok() && d.layer(top).is_err() && self.doc.active_layer == middle
            };
            self.undo();
            check(
                "merge preference selects group or lower layer",
                right_layers && self.doc.editor.document().layers.len() == 3,
                format!("keep clips={keep_clips}; one undo restores all layers"),
            );
        }
        // a shape goes to a new layer, which would stay empty in here
        self.doc.editor = fixture(true, true, Locks::default());
        self.doc.active_layer = base;
        self.begin_shape(Pos2::new(2.0, 2.0), Modifiers::NONE);
        check(
            "no shape is begun in a hidden folder",
            !self.dragging_shape() && self.doc.editor.undo_label().is_none(),
            "refused at the press",
        );
        self.doc.drag = None;
        self.doc.editor = fixture(false, false, Locks::default());
        self.apply(Command::SelectAll);
        let picture = extra::Clip {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
            rgba: vec![255; 4],
            shared: false,
        };
        let pasted = self.paste_clip(picture, None, true);
        let label = self.doc.editor.undo_label();
        let deselected = !self.has_selection();
        self.undo();
        check(
            "pasting over a selection is one step called paste",
            pasted
                && deselected
                && label == Some("paste")
                && self.has_selection()
                && self.doc.editor.document().layers.len() == 1,
            format!("{label:?}"),
        );
        self.doc.editor = original_editor;
        self.ui_cfg = original_config;
        self.doc.active_layer = original_active;
        self.doc.multi = original_multi;
        self.doc.session = original_session;
        self.doc.transform = original_transform;
        self.filter = original_filter;
        self.clip = original_clip;
        self.doc.edit_mask = original_mask;
        self.status = original_status;
        self.doc.visibility.alone = original_alone;
    }

    /// Visibility is inherited from folders and from a clipping group's base.
    /// This preference only relaxes visibility; locks still apply.
    pub(super) fn adjustment_problem(
        &self,
        layer: LayerId,
        position: bool,
        cutting: bool,
    ) -> Option<&'static str> {
        let allow_hidden = self.ui_cfg.allow_hidden_layer_adjustments;
        self.doc
            .adjustment_problem(layer, position, cutting, allow_hidden)
    }

    /// A gesture on the canvas is in progress (no undo, no tool switch):
    /// any [`drag::Drag`], or the button held in one of the edits that stay
    /// open after it (selection, gradient, free transform), on a pen layer,
    /// or on the view or brush size (those belong to the window, not the
    /// document).
    pub(crate) fn busy(&self) -> bool {
        self.mcp_running() || self.gesture_active()
    }

    /// [`Self::busy`] without the AI: something follows the pointer until
    /// its button is let go.
    pub(super) fn gesture_active(&self) -> bool {
        self.doc.drag.is_some()
            || self.doc.sel_drag.as_ref().is_some_and(|d| d.pressed)
            || self.doc.grad.as_ref().is_some_and(|g| g.dragging)
            || self
                .doc
                .transform
                .as_ref()
                .is_some_and(|t| t.drag.is_some())
            || self.pen_dragging()
            || self.zoom_drag.is_some()
            || self.brush_size_drag.is_some()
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
        prepared: Option<sumi_core::command::Prepared>,
    ) -> Option<Outcome> {
        self.cancel_filter();
        self.finish_text(true);
        if self.mcp_running() {
            return None;
        }
        let allow_hidden = self.ui_cfg.allow_hidden_layer_adjustments;
        if let Some(why) = self.doc.command_adjustment_problem(&cmd, allow_hidden) {
            self.status = why.into();
            return None;
        }
        self.apply_allowed(cmd, key, prepared)
    }

    /// The end of [`Self::apply_with`], for a caller that has checked itself
    /// that the layer may be changed (cutting has rules of its own).
    pub(super) fn apply_allowed(
        &mut self,
        cmd: Command,
        key: Option<u64>,
        prepared: Option<sumi_core::command::Prepared>,
    ) -> Option<Outcome> {
        // Any other change applies a transform in progress first (as SAI).
        if self.doc.transform.is_some() {
            self.finish_transform(true);
        }
        let (outcome, status) = self.doc.apply_command(cmd, key, prepared);
        if let Some(status) = status {
            self.status = status;
        }
        outcome
    }

    /// [`Self::apply`] on the active document (`parked` `None`) or on the
    /// parked document slot `parked`, without switching to it.
    pub(super) fn apply_to(&mut self, parked: Option<usize>, cmd: Command) -> Option<Outcome> {
        let Some(document) = parked else {
            return self.apply(cmd);
        };
        self.cancel_filter();
        self.finish_text(true);
        if self.mcp_running() {
            return None;
        }
        let allow_hidden = self.ui_cfg.allow_hidden_layer_adjustments;
        if let Some(why) = self.docs[document]
            .as_ref()?
            .command_adjustment_problem(&cmd, allow_hidden)
        {
            self.status = why.into();
            return None;
        }
        if let Some(t) = self.docs[document].as_mut()?.take_transform() {
            self.end_transform(&t, true, parked);
        }
        let (outcome, status) = self.docs[document].as_mut()?.apply_command(cmd, None, None);
        if let Some(status) = status {
            self.status = status;
        }
        outcome
    }

    pub fn undo(&mut self) {
        self.cancel_filter();
        self.finish_text(true);
        if self.busy() {
            return;
        }
        // Ctrl+Z during a transform cancels it (SAI).
        if self.doc.transform.is_some() {
            self.finish_transform(false);
            return;
        }
        if self.undo_unfinished() {
            return;
        }
        let successors =
            super::doc_edit::successors(self.doc.editor.document(), self.doc.active_layer);
        let author = self.doc.editor.undo_step().map(|s| s.author);
        match self.doc.editor.undo() {
            Ok(label) => {
                let label = zh_label(label);
                self.status = if author == Some(sumi_core::command::Author::Agent) {
                    trf("撤销：{label}（AI）", &[("label", &label)])
                } else {
                    trf("撤销：{label}（用户）", &[("label", &label)])
                };
                self.doc.visibility.alone = None;
                self.journal(Entry::Undo);
            }
            Err(e) => self.status = crate::i18n::error_text(&e),
        }
        self.doc.fix_active_layer(&successors);
    }

    /// Whether something waits on the canvas for its next click or 确定:
    /// a gradient, a click-by-click lasso, a 曲线 or 折线.
    pub(super) fn unfinished(&self) -> bool {
        self.doc.grad.is_some()
            || self.doc.sel_drag.as_ref().is_some_and(|d| d.polygon)
            || self.pen_clicks_pending()
    }

    /// Whether 还原 has anything to take back: a finished step, or something
    /// still open on the canvas (which [`Self::undo`] deals with first).
    pub(crate) fn can_undo(&self) -> bool {
        self.doc.editor.undo_label().is_some() || self.doc.transform.is_some() || self.unfinished()
    }

    /// Undo inside what is still being drawn: a pending gradient goes away,
    /// a lasso, 曲线 or 折线 loses its last point. The finished steps before
    /// it are not touched. False when nothing is unfinished.
    fn undo_unfinished(&mut self) -> bool {
        if self.doc.grad.is_some() {
            self.finish_gradient(false);
        } else if let Some(d) = self.doc.sel_drag.as_mut().filter(|d| d.polygon) {
            d.points.pop();
            if d.points.is_empty() {
                self.doc.sel_drag = None;
            }
        } else {
            return self.undo_pen_click();
        }
        true
    }

    pub fn redo(&mut self) {
        self.cancel_filter();
        self.finish_text(true);
        if self.busy() || self.doc.transform.is_some() || self.unfinished() {
            return;
        }
        let successors =
            super::doc_edit::successors(self.doc.editor.document(), self.doc.active_layer);
        let author = self.doc.editor.redo_step().map(|s| s.author);
        match self.doc.editor.redo() {
            Ok(label) => {
                let label = zh_label(label);
                self.status = if author == Some(sumi_core::command::Author::Agent) {
                    trf("重做：{label}（AI）", &[("label", &label)])
                } else {
                    trf("重做：{label}（用户）", &[("label", &label)])
                };
                self.doc.visibility.alone = None;
                self.journal(Entry::Redo);
            }
            Err(e) => self.status = crate::i18n::error_text(&e),
        }
        self.doc.fix_active_layer(&successors);
    }

    pub(crate) fn history_batch(&mut self, redo: bool) {
        self.finish_text(true);
        if self.busy() || self.doc.transform.is_some() {
            return;
        }
        let batch = if redo {
            self.doc.editor.redo_step()
        } else {
            self.doc.editor.undo_step()
        }
        .map(|s| s.batch);
        while let Some(step) = if redo {
            self.doc.editor.redo_step()
        } else {
            self.doc.editor.undo_step()
        } {
            if Some(step.batch) != batch {
                break;
            }
            let state = self.doc.editor.state_id();
            if redo {
                self.redo();
            } else {
                self.undo();
            }
            if state == self.doc.editor.state_id() {
                break;
            }
        }
    }

    // ---- layers ----

    pub fn flip_layer(&mut self, horizontal: bool) {
        if let Some(why) = self.flippable() {
            self.status = why.into();
            return;
        }
        self.apply(Command::FlipLayer {
            layer: self.doc.active_layer,
            horizontal,
        });
    }

    pub fn rotate_layer(&mut self, clockwise: bool) {
        if let Some(why) = self.flippable() {
            self.status = why.into();
            return;
        }
        self.apply(Command::RotateLayer90 {
            layer: self.doc.active_layer,
            clockwise,
        });
    }

    /// Delete (SAI): clear the active layer's pixels or mask, only the
    /// selected part when there is a selection.
    pub fn clear_layer(&mut self) {
        let target = self.layer_target();
        self.apply(Command::Clear {
            layer: self.doc.active_layer,
            target,
        });
    }

    /// Fill the active layer (or its mask) with the current color.
    pub fn fill_layer(&mut self) {
        let target = self.layer_target();
        self.apply(Command::Fill {
            layer: self.doc.active_layer,
            color: self.color,
            opacity: 1.0,
            target,
        });
    }
}
