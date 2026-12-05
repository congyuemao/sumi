//! Built-in keyboard shortcuts and modal guards.

use super::*;

impl App {
    /// True while a dialog is up (the canvas shortcuts wait).
    pub(crate) fn modal_open(&self) -> bool {
        self.unsaved.is_some()
            || self.recover.is_some()
            || self.color_ui.dialog.is_some()
            || self.color_ui.rename_swatch.is_some()
            || self.asset_manager.is_some()
            || self.asset_creation.is_some()
            || self.new_doc.is_some()
            || self.doc.grow_dlg.is_some()
            || self.doc.canvas_dlg.is_some()
            || self.doc.image_dlg.is_some()
            || self.doc.layer_ui.props.is_some()
            || self.tool_ui.props.is_some()
            || self.confirm_record.is_some()
            || self.settings.is_some()
            || self.filter.is_some()
            || self.jpeg_export.is_some()
            || self.bitmap_export.is_some()
            || self.keys_dlg.is_some()
            || self.tool_ui.tab_rename.is_some()
    }

    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.text_edit.is_some() {
            return;
        }
        if self.mcp_running() {
            self.run_keymap(ctx);
            return;
        }
        if self.modal_open() {
            return;
        }
        if let Some(next) = self.view_step_key(ctx) {
            self.run_act(Act::StepView(next), ctx);
            return;
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        // Every key of the key table (快捷键设置) goes through the user's
        // table; the keys below are the ones it does not have.
        self.run_keymap(ctx);
        if self.modal_open() {
            return;
        }
        let consume =
            |mods, key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(mods, key)));
        // sumi's own extra keys; the key table has no default for either
        if consume(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) {
            self.run_act(Act::Redo, ctx);
        }
        if consume(Modifiers::COMMAND | Modifiers::SHIFT, Key::I) {
            self.run_act(Act::InvertSelection, ctx);
        }
        // egui turns Ctrl+C / X / V (and Ctrl+Insert, Shift+Insert,
        // Shift+Delete) into clipboard events instead of key presses, so the
        // table's Edit_Copy / Cut / Paste never see them. An image-only
        // clipboard arrives as PasteImage; paste() reads the clipboard
        // itself either way.
        let (copy, cut, paste) = ctx.input(|i| {
            let any = |f: fn(&egui::Event) -> bool| i.events.iter().any(f);
            (
                any(|e| matches!(e, egui::Event::Copy)),
                any(|e| matches!(e, egui::Event::Cut)),
                any(|e| matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_))),
            )
        });
        for (pressed, act) in [(copy, Act::Copy), (cut, Act::Cut), (paste, Act::Paste)] {
            if pressed {
                self.run_act(act, ctx);
            }
        }
        if !self.active_view_hidden() {
            self.gesture_keys(ctx);
        }
    }

    /// Enter and Esc finish or cancel what is in progress on the canvas.
    fn gesture_keys(&mut self, ctx: &egui::Context) {
        let (enter, escape) =
            ctx.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        if enter {
            if self.doc.grad.as_ref().is_some_and(|g| !g.dragging) {
                self.finish_gradient(true);
            } else if self.doc.transform.is_some() {
                self.finish_transform(true);
            } else if self.doc.sel_drag.as_ref().is_some_and(|d| d.polygon) {
                self.finish_selection();
            }
        }
        if escape {
            if self.doc.drag.grid_drag().is_some() {
                self.cancel_grid_drag();
            } else if self.doc.drag.text_drag().is_some() {
                self.cancel_text_drag();
            } else if self.doc.drag.shape_drag().is_some() {
                self.cancel_shape();
            } else if self.doc.grad.is_some() {
                self.finish_gradient(false);
            } else if self.doc.transform.is_some() {
                self.finish_transform(false);
            } else if self.doc.sel_drag.is_some() && !self.busy() {
                self.doc.sel_drag = None;
            }
        }
    }
}
