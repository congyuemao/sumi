mod canvas;
mod image;

use eframe::egui::{self, Id, Ui};
use sumi_core::command::{CanvasSizing, DensityUnit, LengthUnit, PrintSettings};
use sumi_core::{Command, Document};

use super::{doc_dpi, items};
use crate::app::{App, PrintFields};
use crate::i18n::tr;
use crate::ui::dialog as dlg;
use crate::ui::paint;
use crate::ui::theme as t;
use crate::ui::widgets;

fn size_units() -> [&'static str; 5] {
    [tr("像素"), tr("英寸"), tr("厘米"), tr("毫米"), "%"]
}
fn print_units() -> [&'static str; 2] {
    [tr("像素/英寸"), tr("像素/厘米")]
}

/// How much wider the unit lists must be than SAI's 104 px for the longest
/// unit name of a longer language (see `dlg::label_room`).
fn unit_room(ctx: &egui::Context, m: &crate::ui::theme::Metrics) -> f32 {
    let names: Vec<&str> = size_units().into_iter().chain(print_units()).collect();
    dlg::label_room(ctx, &names, 80.0, m)
}

impl PrintFields {
    pub(super) fn for_doc(doc: &Document) -> Self {
        let unit = usize::from(doc.file_extra.flags[0]);
        let unit = if unit < 4 { unit } else { 0 };
        let density = usize::from(doc.file_extra.flags[1] == 1);
        Self {
            dpi: doc_dpi(doc),
            input_unit: unit,
            input_density: density,
            display_unit: unit,
            display_density: density,
        }
    }

    fn changes(&self, doc: &Document) -> PrintSettings {
        let old = Self::for_doc(doc);
        PrintSettings {
            // Compare the stored fixed-point value before creating an edit.
            dpi: ((self.dpi / 2.54 * 65536.0).round() as u32 != doc.resolution).then_some(self.dpi),
            unit: (self.display_unit != old.display_unit)
                .then(|| LengthUnit::ALL[self.display_unit]),
            dpi_unit: (self.display_density != old.display_density)
                .then_some([DensityUnit::Ppi, DensityUnit::Ppcm][self.display_density]),
        }
    }

    fn scale(&self, original: u32) -> f64 {
        LengthUnit::ALL
            .get(self.input_unit)
            .map_or(f64::from(original) / 100.0, |unit| {
                unit.pixels_per_unit(self.dpi.max(0.0001))
            })
    }

    fn length_box(
        &self,
        ui: &mut Ui,
        rect: egui::Rect,
        id: Id,
        value: f64,
        m: &crate::ui::theme::Metrics,
    ) -> Option<f64> {
        dlg::number_box(
            ui,
            rect,
            id,
            value,
            if self.input_unit == 0 { 0 } else { 3 },
            m,
        )
        .filter(|v| v.is_finite() && *v > 0.0)
    }

    fn density_box(
        &self,
        ui: &mut Ui,
        rect: egui::Rect,
        id: Id,
        m: &crate::ui::theme::Metrics,
    ) -> Option<f64> {
        let factor = if self.input_density == 1 { 2.54 } else { 1.0 };
        dlg::number_box(ui, rect, id, self.dpi / factor, 3, m)
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| (v * factor).clamp(0.0001, 25400.0))
    }

    fn summary(&self, w: u32, h: u32) -> String {
        // Use millimetres for the print size of a pixel-based document, as in SAI 2.
        let unit = if self.display_unit == 0 {
            3
        } else {
            self.display_unit
        };
        let scale = LengthUnit::ALL[unit].pixels_per_unit(self.dpi.max(0.0001));
        let density = if self.display_density == 1 {
            self.dpi / 2.54
        } else {
            self.dpi
        };
        let unit_label = size_units()[unit];
        format!(
            "{:.2}{} × {:.2}{} ({density:.2} {})",
            f64::from(w) / scale,
            unit_label,
            f64::from(h) / scale,
            unit_label,
            print_units()[self.display_density]
        )
    }
}

fn size_combo(
    ui: &mut Ui,
    rect: egui::Rect,
    id: Id,
    labels: &[&str],
    choice: &mut usize,
    m: &crate::ui::theme::Metrics,
) -> bool {
    if let Some(i) = widgets::combo(
        ui,
        rect,
        id,
        labels[*choice],
        &items(labels),
        Some(*choice),
        true,
        m,
    ) {
        *choice = i;
        true
    } else {
        false
    }
}

fn pixel_side(px: f64) -> u32 {
    px.round()
        .clamp(1.0, f64::from(sumi_core::document::MAX_SIDE)) as u32
}

impl App {
    fn commit_canvas_size(&mut self, size: CanvasSizing, fields: &PrintFields) {
        let doc = self.doc.editor.document();
        let print = fields.changes(doc);
        if size.dimensions() != (doc.width, doc.height) {
            self.apply(size.command(print));
        } else if print != PrintSettings::default() {
            self.apply(Command::SetCanvasPrint { print, size: None });
        }
    }
}

/// How much the before/after block's label column grows for a longer
/// language (see `dlg::label_room`). The column ends 75 px from the
/// window's border, but 画布大小 has a tab frame 8 px inside it: measured
/// from 69 px, the labels keep clear of that frame too.
fn before_after_room(ctx: &egui::Context, m: &crate::ui::theme::Metrics) -> f32 {
    dlg::left_labels(ctx, &[tr("像素大小："), tr("打印尺寸：")], 69.0, m)
}

/// The 更改前 / 更改后 sections of the size dialogs.
fn before_after(
    ui: &Ui,
    c: egui::Rect,
    top: f32,
    before: (u32, u32, &PrintFields),
    after: (u32, u32, &PrintFields),
    m: &crate::ui::theme::Metrics,
) {
    let s = m.scale;
    let q = |v: f32| (v * s).round();
    let (x0, x1) = (c.min.x + q(7.0), c.max.x - q(7.0));
    let mut y = top;
    for (title, (w, h, print)) in [(tr("更改前"), before), (tr("更改后"), after)] {
        y = dlg::section(ui, x0, x1, y, title, m) + q(6.0);
        let lr = c.min.x + q(75.0 + before_after_room(ui.ctx(), m));
        dlg::label_right(ui, lr, y + q(6.0), tr("像素大小："), m);
        paint::text_at(
            ui.painter(),
            lr + q(6.0),
            y + q(6.0),
            &format!("{w} × {h}"),
            m.font,
            t::TEXT,
        );
        dlg::label_right(ui, lr, y + q(21.0), tr("打印尺寸："), m);
        paint::text_at(
            ui.painter(),
            lr + q(6.0),
            y + q(21.0),
            &print.summary(w, h),
            m.font,
            t::TEXT,
        );
        y += q(40.0);
    }
}
