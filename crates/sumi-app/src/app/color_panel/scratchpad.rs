use eframe::egui::{self, Id, Sense, Ui};

use super::App;
use crate::i18n::tr;
use crate::ui::icons::Icon;
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets;

impl App {
    /// SAI's scratch pad: local undo/redo, brush size, clear, then the raster.
    pub(super) fn scratchpad(&mut self, ui: &mut Ui, x0: f32, y: f32, w: f32) -> f32 {
        let m = self.metrics;
        let s = m.scale;
        let p = ui.painter().clone();
        let h = (20.0 * s).round();
        let bw = (23.0 * s).round();
        // In SAI 2 (2024), the pad has its own Undo and Redo buttons.
        // The eraser button on the right clears the pad by zeroing its
        // tiles and keeping the previous tiles for undo.
        if let Some(icons) = &self.icons {
            let undo = widgets::dark_icon_button(
                ui,
                icons,
                r(x0, y, bw, h),
                Icon::Undo,
                self.scratch_pad.can_undo(),
                Id::unique("sumi-pad-undo"),
            );
            if undo.on_hover_text(tr("撤销调色盘")).clicked() {
                self.scratch_pad.undo();
            }
            let redo = widgets::dark_icon_button(
                ui,
                icons,
                r(x0 + bw + 3.0, y, bw, h),
                Icon::Redo,
                self.scratch_pad.can_redo(),
                Id::unique("sumi-pad-redo"),
            );
            if redo.on_hover_text(tr("重做调色盘")).clicked() {
                self.scratch_pad.redo();
            }
        }
        let vb = r(
            x0 + 2.0 * bw + (11.0 * s).round(),
            y + 1.0,
            (91.0 * s).round(),
            h - 2.0,
        );
        self.ui_cfg.scratchpad_size = self.ui_cfg.scratchpad_size.clamp(1.0, 100.0);
        if let Some(f) = widgets::value_bar(
            ui,
            vb,
            Id::unique("sumi-pad-size"),
            self.ui_cfg.scratchpad_size / 100.0,
            &format!("{:.0}", self.ui_cfg.scratchpad_size),
            true,
            &m,
        ) {
            self.ui_cfg.scratchpad_size = (f * 100.0).round().max(1.0);
        }
        paint::text_at(
            &p,
            vb.min.x + 4.0,
            vb.center().y,
            tr("画笔大小"),
            m.font,
            t::TEXT,
        );
        if let Some(icons) = &self.icons {
            let clear = widgets::dark_icon_button(
                ui,
                icons,
                r(vb.max.x + (7.0 * s).round(), y, bw, h),
                Icon::GEraser,
                true,
                Id::unique("sumi-pad-clear"),
            );
            if clear.on_hover_text(tr("清除调色盘")).clicked() {
                self.scratch_pad.clear();
            }
        }
        let menu = r(x0 + w - (16.0 * s).round(), y, (16.0 * s).round(), h);
        self.scratch_book_menu(ui, menu);
        let pad = r(
            x0,
            y + h + (4.0 * s).round(),
            w,
            (self.ui_cfg.scratchpad_height.clamp(24.0, 512.0) * s).round(),
        );
        paint::sai_box(&p, pad, &paint::SUNKEN);
        if let Some(error) = self.scratch_pad.load_error_text() {
            if ui
                .put(
                    pad.shrink(2.0),
                    egui::Button::new(tr("读取失败，单击以重试")),
                )
                .on_hover_text(error)
                .clicked()
                && let Err(e) = self.select_scratch_book(self.ui_cfg.active_scratch_book)
            {
                self.status = e;
            }
            return pad.max.y + (5.0 * s).round();
        }
        self.scratch_pad.area = pad.shrink(2.0);
        if !self.mcp_running() {
            self.scratch_pad.grow(
                (self.scratch_pad.area.width() / s).ceil() as u32,
                (self.scratch_pad.area.height() / s).ceil() as u32,
            );
        }
        ui.interact(
            self.scratch_pad.area,
            Id::unique("sumi-pad"),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(egui::CursorIcon::Crosshair);
        self.pad_input(ui);
        self.scratch_pad.end_frame(ui.ctx());
        self.scratch_pad.paint(ui, s);
        pad.max.y + (5.0 * s).round()
    }
}
