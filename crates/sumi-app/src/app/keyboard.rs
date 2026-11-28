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
            || self.grow_dlg.is_some()
            || self.canvas_dlg.is_some()
            || self.image_dlg.is_some()
            || self.layer_ui.props.is_some()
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
        // Consume cycling before the configurable table and Tab panel toggles.
        let reverse = ctx.input_mut(|i| {
            i.consume_shortcut(&KeyboardShortcut::new(
                Modifiers::CTRL | Modifiers::SHIFT,
                Key::Tab,
            ))
        });
        let forward = !reverse
            && ctx.input_mut(|i| {
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::CTRL, Key::Tab))
            });
        if reverse || forward {
            self.cancel_shortcut_holds();
            let count = self.doc_count();
            self.switch_doc((self.active + if reverse { count - 1 } else { 1 }) % count);
            return;
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        // the user's key table first (SAI's 快捷键设置)
        self.run_keymap(ctx);
        if self.modal_open() {
            return;
        }
        let shortcut = |m, k| KeyboardShortcut::new(m, k);
        let consume = |m, k| ctx.input_mut(|i| i.consume_shortcut(&shortcut(m, k)));
        let redo_shift = shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
        if ctx.input_mut(|i| {
            i.consume_shortcut(&redo_shift)
                || i.consume_shortcut(&shortcut(Modifiers::COMMAND, Key::Y))
        }) {
            self.run_act(Act::Redo, ctx);
        }
        if consume(Modifiers::COMMAND, Key::Z) {
            self.run_act(Act::Undo, ctx);
        }
        let save_as = shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
        if ctx.input_mut(|i| i.consume_shortcut(&save_as)) {
            self.run_act(Act::SaveAs, ctx);
            return;
        }
        if consume(Modifiers::COMMAND, Key::S) {
            self.run_act(Act::Save, ctx);
            return;
        }
        if consume(Modifiers::COMMAND, Key::W) {
            self.request_close_doc(self.active);
            return;
        }
        if consume(Modifiers::COMMAND, Key::O) {
            self.run_act(Act::Open, ctx);
            return;
        }
        if consume(Modifiers::COMMAND, Key::N) {
            self.request(Pending::NewDocument);
        }
        if consume(Modifiers::COMMAND, Key::B) {
            self.request(Pending::NewFromClipboard);
        }
        let visible = !self.active_view_hidden();
        if visible {
            self.document_shortcuts(ctx);
        }
        let area = self.canvas_area;
        // single keys (SAI): X swap colors, - transparent color, H mirror
        // view, F transfer down, 0–9 density, Tab panels, F11 full screen,
        // arrows scroll the view
        let (swap, minus, mirror, transfer, tab, f11, digit, arrows) = ctx.input(|i| {
            let plain = i.modifiers.is_none();
            let digit = [
                Key::Num0,
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
            ]
            .iter()
            .position(|k| plain && i.key_pressed(*k));
            let arrows = [
                (Key::ArrowLeft, Vec2::new(40.0, 0.0)),
                (Key::ArrowRight, Vec2::new(-40.0, 0.0)),
                (Key::ArrowUp, Vec2::new(0.0, 40.0)),
                (Key::ArrowDown, Vec2::new(0.0, -40.0)),
            ]
            .iter()
            .filter(|(k, _)| plain && i.key_pressed(*k))
            .fold(Vec2::ZERO, |acc, (_, v)| acc + *v);
            (
                plain && i.key_pressed(Key::X),
                plain && i.key_pressed(Key::Minus),
                plain && i.key_pressed(Key::H),
                plain && i.key_pressed(Key::F),
                plain && i.key_pressed(Key::Tab),
                i.key_pressed(Key::F11) || (i.modifiers.shift_only() && i.key_pressed(Key::Tab)),
                digit,
                arrows,
            )
        });
        if swap {
            self.swap_colors();
        }
        if minus {
            self.toggle_transparent();
        }
        if mirror && visible {
            self.view.toggle_mirror(area);
        }
        if transfer && visible && !self.busy() {
            self.merge_down(true);
        }
        if tab {
            self.ui_cfg.show_all_panels = !self.ui_cfg.show_all_panels;
        }
        if f11 {
            self.toggle_fullscreen(ctx);
        }
        if let Some(d) = digit {
            // 1–9 = 10–90 %, 0 = 100 %
            let density = if d == 0 { 1.0 } else { d as f32 / 10.0 };
            self.brush_mut().density = density;
        }
        if visible && arrows != Vec2::ZERO {
            self.view.offset += arrows;
            self.auto_fit = false;
        }
        let (picked, picked_canvas, smaller, bigger) = ctx.input(|i| {
            let plain = i.modifiers.is_none();
            let picked = ToolKind::ALL
                .into_iter()
                .find(|&t| plain && tool_key(t).is_some_and(|k| i.key_pressed(k)));
            let picked_canvas = CanvasTool::ALL
                .into_iter()
                .find(|t| plain && t.key().is_some_and(|k| i.key_pressed(k)));
            (
                picked,
                picked_canvas,
                plain && i.key_pressed(Key::OpenBracket),
                plain && i.key_pressed(Key::CloseBracket),
            )
        });
        if !self.busy() {
            if let Some(t) = picked {
                self.set_brush_tool(t);
            }
            if let Some(t) = picked_canvas {
                self.set_canvas_tool(t);
            }
        }
        if smaller || bigger {
            let limit = self.brush_size_limit();
            let b = self.brush_mut();
            let f = if bigger { 1.15 } else { 1.0 / 1.15 };
            b.size = (b.size * f).clamp(0.5, limit);
        }
    }

    /// Built-in editing keys and navigation for the visible canvas.
    fn document_shortcuts(&mut self, ctx: &egui::Context) {
        let consume =
            |mods, key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(mods, key)));
        if consume(Modifiers::COMMAND | Modifiers::ALT, Key::Num0) {
            self.zoom_to(1.0);
        }
        if consume(Modifiers::COMMAND, Key::Num0) {
            self.request_fit();
        }
        // clipboard
        if ctx.input_mut(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)))
            && !self.busy()
        {
            self.copy();
        }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Cut))) && !self.busy() {
            self.cut();
        }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))))
            && !self.busy()
        {
            self.paste(false);
        }
        // layers (SAI): Ctrl+E merge down, Shift+Ctrl+[ / ] top / bottom,
        // Alt+[ / ] the layer above / below becomes current
        if consume(Modifiers::COMMAND, Key::E) {
            self.merge_down(false);
        }
        // Ctrl+R shows / hides the ruler (SAI's default key table)
        if consume(Modifiers::COMMAND, Key::R) {
            self.toggle_ruler();
        }
        if consume(Modifiers::COMMAND | Modifiers::SHIFT, Key::OpenBracket) {
            self.layer_to_end(true);
        }
        if consume(Modifiers::COMMAND | Modifiers::SHIFT, Key::CloseBracket) {
            self.layer_to_end(false);
        }
        if consume(Modifiers::ALT, Key::OpenBracket) {
            self.step_active(true);
        }
        if consume(Modifiers::ALT, Key::CloseBracket) {
            self.step_active(false);
        }
        if consume(Modifiers::ALT, Key::Delete) && !self.busy() {
            self.fill_layer();
        }
        // view (SAI): Shift+PageUp / PageDown turn, PageUp / PageDown zoom,
        // Home / Shift+Home reset position / angle
        let area = self.canvas_area;
        let step = std::f32::consts::PI / 12.0;
        if consume(Modifiers::SHIFT, Key::PageUp) {
            self.view.rotate_at(area, area.center(), -step);
            self.auto_fit = false;
        }
        if consume(Modifiers::SHIFT, Key::PageDown) {
            self.view.rotate_at(area, area.center(), step);
            self.auto_fit = false;
        }
        if consume(Modifiers::SHIFT, Key::Home) {
            self.view.set_angle(area, 0.0);
        }
        if consume(Modifiers::NONE, Key::Home) {
            self.reset_view_position();
        }
        for (key, f) in [(Key::PageUp, 1.25f32), (Key::PageDown, 0.8)] {
            if consume(Modifiers::NONE, key) {
                let at = ctx
                    .pointer_hover_pos()
                    .filter(|p| area.contains(*p))
                    .unwrap_or(area.center());
                self.view.zoom_at(area, at, f);
                self.auto_fit = false;
            }
        }
        // selection (SAI: Ctrl+A, Ctrl+D, Ctrl+H; invert has no SAI default)
        if consume(Modifiers::COMMAND | Modifiers::SHIFT, Key::I) {
            self.invert_selection();
        }
        if consume(Modifiers::COMMAND, Key::A) {
            self.select_all();
        }
        if consume(Modifiers::COMMAND, Key::D) {
            self.deselect();
        }
        if consume(Modifiers::COMMAND, Key::H) {
            self.show_selection = !self.show_selection;
        }
        if consume(Modifiers::COMMAND, Key::T) {
            self.toggle_transform();
        }
        if consume(Modifiers::COMMAND, Key::U) {
            self.open_filter(filters::FilterKind::HueSaturation);
        }
        // Ctrl+[ / Ctrl+]: layer up / down (SAI)
        if consume(Modifiers::COMMAND, Key::OpenBracket) {
            crate::layers::raise_layer(self, true);
        }
        if consume(Modifiers::COMMAND, Key::CloseBracket) {
            crate::layers::raise_layer(self, false);
        }
        // Ctrl+arrows: move the selected pixels (or the layer) 1 px, Shift 10
        let step = if ctx.input(|i| i.modifiers.shift) {
            10
        } else {
            1
        };
        for (key, dx, dy) in [
            (Key::ArrowLeft, -1, 0),
            (Key::ArrowRight, 1, 0),
            (Key::ArrowUp, 0, -1),
            (Key::ArrowDown, 0, 1),
        ] {
            if (consume(Modifiers::COMMAND, key) || consume(Modifiers::ALT, key)) && !self.busy() {
                if let Some(why) = self.movable() {
                    self.status = why.into();
                } else {
                    self.apply(Command::MovePixels {
                        layer: self.active_layer,
                        dx: dx * step,
                        dy: dy * step,
                    });
                }
            }
        }
        let (enter, escape, delete) = ctx.input(|i| {
            (
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Delete) && i.modifiers.is_none(),
            )
        });
        if enter {
            if self.grad.as_ref().is_some_and(|g| !g.dragging) {
                self.finish_gradient(true);
            } else if self.transform.is_some() {
                self.finish_transform(true);
            } else if self.sel_drag.as_ref().is_some_and(|d| d.polygon) {
                self.finish_selection();
            }
        }
        if escape {
            if self.grids.drag.is_some() {
                self.cancel_grid_drag();
            } else if self.text_drag.is_some() {
                self.cancel_text_drag();
            } else if self.shape_drag.is_some() {
                self.cancel_shape();
            } else if self.grad.is_some() {
                self.finish_gradient(false);
            } else if self.transform.is_some() {
                self.finish_transform(false);
            } else if self.sel_drag.is_some() && !self.busy() {
                self.sel_drag = None;
            }
        }
        if delete && !self.busy() {
            self.clear_layer();
        }
    }
}
