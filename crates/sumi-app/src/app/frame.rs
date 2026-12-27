//! The eframe application lifecycle.

use super::*;
use crate::i18n::tr;

// A call counts as busy even while waiting for a worker. Snapshots and
// completion wake us themselves. Only the progress text needs a timer.
// A released polygon is already animated by paint_canvas's dash timer.
fn activity_repaint(busy: bool, call: bool, pointer_down: bool) -> Option<Duration> {
    if call && !pointer_down {
        Some(Duration::from_millis(100))
    } else if busy {
        Some(Duration::ZERO)
    } else {
        None
    }
}

pub(super) fn bar_menus(
    ctx: &egui::Context,
    open: bool,
    build: impl FnOnce() -> Vec<crate::ui::menu::Menu<super::Act>>,
) -> std::sync::Arc<[crate::ui::menu::Menu<super::Act>]> {
    if open {
        return build().into();
    }
    // Obtain the order and translated titles from the real menus once
    // per language. Keeping a second list here could send a click to a
    // different menu after a title is added or reordered.
    let key = egui::Id::unique(("sumi-menu-titles", crate::i18n::lang()));
    if let Some(titles) = ctx.data(|d| d.get_temp(key)) {
        return titles;
    }
    let mut menus = build();
    for menu in &mut menus {
        menu.entries = Vec::new();
    }
    let titles: std::sync::Arc<[_]> = menus.into();
    ctx.data_mut(|d| d.insert_temp(key, titles.clone()));
    titles
}

#[test]
fn closed_menu_bar_reuses_only_titles_and_open_menus_stay_fresh() {
    let ctx = egui::Context::default();
    let mut builds = 0;
    let mut build = || {
        builds += 1;
        vec![crate::ui::menu::Menu {
            title: "T",
            entries: vec![crate::ui::menu::Entry::Sep],
        }]
    };
    for _ in 0..3 {
        let bar = bar_menus(&ctx, false, &mut build);
        assert_eq!(bar[0].title, "T");
        assert!(bar[0].entries.is_empty());
    }
    for _ in 0..2 {
        assert_eq!(bar_menus(&ctx, true, &mut build)[0].entries.len(), 1);
    }
    assert_eq!(builds, 3);
}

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
        self.match_tool_to_layer();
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
        if self.unsaved.is_some() || self.file_viewer_open() {
            // The custom menu bar also opens on raw pointer presses behind a dialog.
            self.menu.close();
        } else if ctx.input(|i| {
            // Closed menus only handle Alt mnemonics. Open ones also
            // consume releases and typed text, even without a command.
            // None opens while something is dragged: Alt is held to pick a
            // color, and a menu would take the release that ends the drag.
            (was_open || (i.modifiers.alt && !self.gesture_active()))
                && i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)))
        }) && let Some(act) = crate::ui::menu::keys(&ctx, &self.menus(), &mut self.menu)
        {
            self.run_act(act, &ctx);
        }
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
            // Nothing cancels the closing from here on, and this frame has
            // already taken what other starts handed over.
            crate::single_instance::stop_accepting();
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
        // A checkpoint that is due but could not start yet (the last one is
        // still being written) must not wait for the next input: entries may
        // be held back for it.
        if (self.doc.session.as_ref()).is_some_and(|s| s.checkpoint_due()) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        self.update_title(&ctx);
        // Drop a .sai2 file onto the window to open it, a PNG to paste it.
        ctx.input(|i| {
            let files = i.raw.dropped_files.iter();
            let paths = files.map(|f| f.path().to_path_buf());
            self.dropped
                .extend(paths.filter(|p| !p.as_os_str().is_empty()));
        });
        if !self.dropped.is_empty() && (self.modal_open() || self.busy()) {
            // look again soon: the end of an AI call brings no input
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if !self.dropped.is_empty() {
            let dropped = std::mem::take(&mut self.dropped).into_iter();
            let (images, documents): (Vec<_>, Vec<_>) = dropped.partition(|path| {
                path.extension().is_some_and(|e| {
                    ["png", "jpg", "jpeg"]
                        .iter()
                        .any(|x| e.eq_ignore_ascii_case(x))
                })
            });
            // Pictures first: they go into the document that is open now.
            for path in images {
                self.paste_png_file(&path);
            }
            // A file that asks "reopen?" keeps the ones after it waiting.
            self.open_paths(documents);
        }

        let call = self.mcp_running();
        if let Some(delay) = activity_repaint(
            self.busy(),
            call,
            call && ctx.input(|i| i.pointer.any_down()),
        ) {
            ctx.request_repaint_after(delay);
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
        crate::single_instance::stop_accepting();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_gestures_repaint_immediately_but_idle_calls_and_polygons_do_not() {
        assert_eq!(activity_repaint(true, false, true), Some(Duration::ZERO));
        // Pen input can continue after egui's pointer has gone up.
        assert_eq!(activity_repaint(true, false, false), Some(Duration::ZERO));
        assert_eq!(activity_repaint(true, true, true), Some(Duration::ZERO));
        assert_eq!(
            activity_repaint(true, true, false),
            Some(Duration::from_millis(100))
        );
        assert_eq!(activity_repaint(false, false, false), None);
    }
}
