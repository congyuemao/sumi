//! The eframe application lifecycle.

use super::*;
use crate::i18n::tr;

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.gpu_display.pace_window();
        SelfTest::hook(self, ctx, raw_input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        crate::ui::ensure_fonts(&ctx);
        crate::ui::paint::install_cut_tooltips(&ctx);
        // Switching documents and undo can also replace the active layer.
        self.clear_foreign_custom_tool();
        self.poll_mcp(&ctx);
        if let Some(files) = crate::single_instance::take() {
            self.open_handed_over(frame, files);
        }
        if self.doc.editor.spill_busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.report_spill_warning();
        if self.mcp_running()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.stop_mcp();
        }
        if let Err(error) =
            crate::environment::install_system_menu(frame, self.ui_cfg.alt_space_system_menu)
        {
            self.status = error;
        }
        if let Some(test) = &mut self.selftest {
            test.environment_frame(frame, self.ui_cfg.alt_space_system_menu);
        }
        self.update_scale(&ctx);
        // charge the previous frame's whole cost to the side that drew it
        self.gpu_display.end_frame(frame.info().cpu_usage);
        self.gpu_display.configure(self.ui_cfg.rendering);
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if self.tablet.update(frame, self.ui_cfg.tablet_api, focused) {
            self.doc.pen_force = None;
        }
        // Only while the pen is near: an idle window must not redraw at 125 Hz.
        if focused && self.tablet.near() {
            ctx.request_repaint_after(Duration::from_millis(8));
        }
        if self.border_focus != Some(focused) {
            self.border_focus = Some(focused);
            let c = if focused {
                crate::ui::theme::FRAME
            } else {
                crate::ui::theme::FRAME_INACTIVE
            };
            crate::ui::dwm::set_border_color(frame, c);
            crate::ui::dwm::no_shadow_strip(frame);
            crate::ui::pen::install(frame);
        }
        if self.text_edit.is_some()
            && (self.tool.canvas() != Some(CanvasTool::Text)
                || self.modal_open()
                || self.menu.is_open())
        {
            self.finish_text(true);
        }
        let text_input = self.text_input(&ctx);
        self.update_shortcut_state(&ctx);
        // the open menu (or Alt+letter) gets the keys first
        let was_open = self.menu.is_open();
        let menus = self.menus();
        if self.unsaved.is_some() || self.file_viewer_open() {
            // The custom menu bar also opens on raw pointer presses behind a dialog.
            self.menu.close();
        } else if let Some(act) = crate::ui::menu::keys(&ctx, &menus, &mut self.menu) {
            self.run_act(act, &ctx);
        }
        drop(menus);
        // keys that went to a menu (also the one that closed it) are not
        // shortcuts
        if !text_input && !was_open && !self.menu.is_open() {
            self.shortcuts(&ctx);
        }
        // switching layers applies a transform in progress (SAI)
        if self
            .doc
            .transform
            .as_ref()
            .is_some_and(|t| t.layer != self.doc.active_layer && t.drag.is_none())
        {
            self.finish_transform(true);
        }

        // closing with unsaved changes asks first
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && self.selftest.is_none()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.mcp_running() {
                // The document is with the AI's worker until the call ends.
                self.status = tr("AI 正在作画，请先单击“停止”再关闭").into();
            }
            self.request(Pending::Close);
        }
        if std::mem::take(&mut self.send_close) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        self.scratch_pad.area = Rect::NOTHING;
        self.sai_frame(ui);
        self.floating_panels(&ctx);
        if !self.scratch_pad.area.is_positive() {
            self.scratch_pad.interrupt_input();
        }
        self.show_reference_views(&ctx);
        self.show_reference_images(&ctx);

        let had_save_prompt = self.unsaved.is_some();
        self.dialogs(&ctx);
        panels::open_warnings_window(self, &ctx);
        // Enter/Esc in the closing viewer belongs to that viewer alone.
        if had_save_prompt {
            self.document_save_prompt(&ctx);
        } else if self.unsaved.is_some() || self.send_close {
            ctx.request_repaint();
        }
        if !self.open_queue.is_empty() {
            self.open_queued();
            ctx.request_repaint();
        }
        self.recover_dialog(&ctx);
        self.maybe_checkpoint();
        self.update_title(&ctx);
        // Drop a .sai2 file onto the window to open it, a PNG to paste it.
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect::<Vec<_>>()
        });
        for path in dropped {
            if self.modal_open() || self.busy() {
                break;
            }
            let png = path.extension().is_some_and(|e| {
                ["png", "jpg", "jpeg"]
                    .iter()
                    .any(|x| e.eq_ignore_ascii_case(x))
            });
            if png {
                self.paste_png_file(&path);
            } else {
                self.request(Pending::OpenPath(path));
            }
        }

        if self.busy() || self.doc.sel_drag.is_some() {
            ctx.request_repaint();
        }
        crate::ui::paint::end_frame();
        if let Some(mut test) = self.selftest.take() {
            test.check_frame(self, &ctx);
            self.selftest = Some(test);
        }
        if self.pending_migration_settings() != Default::default()
            && !ctx.input(|i| i.pointer.any_down())
            && self.retry_migration_settings().is_err()
        {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if !self.pending_migration_settings().ui {
            self.save_ui_config(&ctx);
        }
        self.save_tools(&ctx);
        crate::startup_timing::frame_done(&ctx);
    }

    fn on_exit(&mut self) {
        self.tablet = Default::default();
        self.stop_mcp();
        self.mcp.host = None;
        if let Err(e) = self.save_scratch_book() {
            eprintln!("sumi: cannot save scratch pad: {e}");
        }
        if let Err(e) = self
            .tools_snapshot()
            .save_if_changed(&mut self.tools_saved, &self.tools_path)
        {
            eprintln!("sumi: cannot save tool settings: {e}");
        }
        if let Err(e) = self.retry_migration_settings() {
            eprintln!("sumi: cannot save imported settings: {e}");
        }
        if !self.pending_migration_settings().ui
            && self.ui_cfg != self.ui_cfg_saved
            && let Err(e) = self.ui_cfg.save(&self.ui_cfg_path)
        {
            eprintln!("sumi: cannot save interface settings: {e}");
        }
        self.clear_migration_settings_retry();
    }
}
