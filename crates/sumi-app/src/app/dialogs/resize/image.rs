//! Resampling and print-size edits share a draft. In locked mode a length
//! edit changes DPI instead of pixels. The document changes only on OK.

use eframe::egui::{self, Id, Ui, pos2, vec2};
use sumi_core::command::{CanvasSizing, LengthUnit};
use sumi_core::resample::Mode;

use super::canvas::SizeRows;
use super::{before_after, pixel_side, print_units, size_combo, size_units};
use crate::app::dialogs::mode_label;
use crate::app::{App, ImageSizeDialog, PrintFields};
use crate::i18n::tr;
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::r;
use crate::ui::theme::Metrics;
use crate::ui::widgets::{self, DropItem};
use sumi_core::Document;

impl App {
    pub(in crate::app::dialogs) fn image_size_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.doc.image_dlg.take() else {
            return;
        };
        let answer = show(ctx, &self.metrics, self.doc.editor.document(), &mut d);
        if answer.is_some() {
            dlg::reset_focus(ctx, &[Id::unique("is-w")]);
        }
        match answer {
            Some(Answer::Ok) => {
                let size = CanvasSizing::Resample {
                    width: d.width,
                    height: d.height,
                    mode: d.mode,
                };
                self.commit_canvas_size(size, &d.print);
            }
            Some(Answer::Cancel) => {}
            None => self.doc.image_dlg = Some(d),
        }
    }
}

impl ImageSizeDialog {
    fn locked_percent(&self) -> bool {
        self.lock_pixels && self.print.input_unit == 4
    }

    /// The other dimension follows the original aspect ratio, using the
    /// rounded edited side. Do this before drawing the next field.
    fn edit_length(&mut self, horizontal: bool, v: f64, (ow, oh): (u32, u32), original_dpi: f64) {
        if self.lock_pixels {
            let px = if horizontal { self.width } else { self.height };
            let dpi = if self.locked_percent() {
                original_dpi * 100.0 / v
            } else {
                f64::from(px) / (v * LengthUnit::ALL[self.print.input_unit].pixels_per_unit(1.0))
            };
            self.print.dpi = dpi.clamp(0.0001, 25400.0);
        } else {
            let original = if horizontal { ow } else { oh };
            let side = pixel_side(v * self.print.scale(original));
            if horizontal {
                self.width = side;
                if self.keep_ratio {
                    self.height = pixel_side(f64::from(side) * f64::from(oh) / f64::from(ow));
                }
            } else {
                self.height = side;
                if self.keep_ratio {
                    self.width = pixel_side(f64::from(side) * f64::from(ow) / f64::from(oh));
                }
            }
        }
        self.dpi_base = (self.width, self.height, self.print.dpi);
    }

    fn edit_density(&mut self, dpi: f64) {
        // Repeated edits use the same reference size to avoid accumulating
        // pixel rounding error. Only a length edit or checkbox resets it.
        if !self.lock_pixels && self.dpi_base.2 > 0.0 {
            let ratio = dpi / self.dpi_base.2;
            self.width = pixel_side(f64::from(self.dpi_base.0) * ratio);
            self.height = pixel_side(f64::from(self.dpi_base.1) * ratio);
        }
        self.print.dpi = dpi;
    }

    fn reset_size(&mut self, (ow, oh): (u32, u32), dpi: f64) {
        self.width = ow;
        self.height = oh;
        self.print.dpi = dpi;
        self.dpi_base = (ow, oh, dpi);
    }
}

fn show(
    ctx: &egui::Context,
    m: &Metrics,
    doc: &Document,
    d: &mut ImageSizeDialog,
) -> Option<Answer> {
    let q = |v: f32| (v * m.scale).round();
    let (ow, oh) = (doc.width, doc.height);
    let before = PrintFields::for_doc(doc);
    let e = dlg::left_labels(
        ctx,
        &[
            tr("宽度："),
            tr("高度："),
            tr("打印分辨率："),
            tr("重新取样："),
            tr("宽高显示单位："),
            tr("打印分辨率显示单位："),
        ],
        141.0,
        m,
    );
    let u = super::unit_room(ctx, m);
    dlg::show(
        ctx,
        "sumi-image-size",
        tr("图像大小"),
        vec2(418.0 + (e + u).max(super::before_after_room(ctx, m)), 423.0),
        true,
        m,
        |ui, c| {
            let rows = SizeRows::new(c, m, 141.0 + e, 147.0 + e, 124.0, u);
            dimensions(ui, &rows, d, (ow, oh), before.dpi);
            resampling(ui, &rows, d, (ow, oh), before.dpi);
            display_units(ui, &rows, &mut d.print);
            before_after(
                ui,
                c,
                c.min.y + q(228.0),
                (ow, oh, &before),
                (d.width, d.height, &d.print),
                m,
            );
            dlg::ok_cancel(ui, c, m)
        },
    )
}

fn dimensions(
    ui: &mut Ui,
    rows: &SizeRows<'_>,
    d: &mut ImageSizeDialog,
    (ow, oh): (u32, u32),
    original_dpi: f64,
) {
    let m = rows.m;
    dlg::focus_once(ui, Id::unique("is-w"), 10);
    for (horizontal, top, original, id, label) in [
        (true, 13.0, ow, "is-w", tr("宽度：")),
        (false, 39.0, oh, "is-h", tr("高度：")),
    ] {
        let rect = rows.field(ui, top, label);
        let px = if horizontal { d.width } else { d.height };
        // With pixel dimensions locked, the percentage compares the print
        // size with its size at the original DPI, as in SAI 2.
        let shown = if d.locked_percent() {
            original_dpi / d.print.dpi.max(0.0001) * 100.0
        } else {
            f64::from(px) / d.print.scale(original)
        };
        let enabled = !d.lock_pixels || d.print.input_unit != 0;
        // Keep this child even when enabled to preserve automatic IDs.
        let value = ui
            .add_enabled_ui(enabled, |ui| {
                d.print.length_box(ui, rect, Id::unique(id), shown, m)
            })
            .inner;
        if let Some(v) = value {
            d.edit_length(horizontal, v, (ow, oh), original_dpi);
        }
    }
    rows.unit(ui, 26.0, "is-unit", &size_units(), &mut d.print.input_unit);
    let rect = rows.field(ui, 67.0, tr("打印分辨率："));
    if let Some(dpi) = d.print.density_box(ui, rect, Id::unique("is-dpi"), m) {
        d.edit_density(dpi);
    }
    rows.unit(
        ui,
        67.0,
        "is-dpi-unit",
        &print_units(),
        &mut d.print.input_density,
    );
}

fn resampling(
    ui: &mut Ui,
    rows: &SizeRows<'_>,
    d: &mut ImageSizeDialog,
    original: (u32, u32),
    original_dpi: f64,
) {
    let SizeRows { x, c, h, m, .. } = *rows;
    let q = |v: f32| (v * m.scale).round();
    let mode = rows.field(ui, 96.0, tr("重新取样："));
    let modes: Vec<DropItem> = Mode::ALL
        .iter()
        .map(|md| DropItem::Text(mode_label(*md).into()))
        .collect();
    let cur = Mode::ALL.iter().position(|md| *md == d.mode);
    if let Some(i) = widgets::combo(
        ui,
        r(x, mode.min.y, q(232.0), h),
        Id::unique("is-mode"),
        mode_label(d.mode),
        &modes,
        cur,
        !d.lock_pixels,
        m,
    ) {
        d.mode = Mode::ALL[i];
    }
    let (resp, _) = widgets::check_box(
        ui,
        pos2(x, c.min.y + q(121.0)),
        tr("约束长宽比"),
        d.keep_ratio,
        !d.lock_pixels,
        Id::unique("is-keep"),
        m,
    );
    if resp.clicked() {
        d.keep_ratio = !d.keep_ratio;
    }
    let (lock, _) = widgets::check_box(
        ui,
        pos2(x, c.min.y + q(140.0)),
        tr("锁定图像像素"),
        d.lock_pixels,
        true,
        Id::unique("is-lock"),
        m,
    );
    if lock.clicked() {
        d.lock_pixels = !d.lock_pixels;
    }
    // Toggling either checkbox resets the draft dimensions and DPI, as in SAI 2.
    if resp.clicked() || lock.clicked() {
        d.reset_size(original, original_dpi);
    }
}

fn display_units(ui: &mut Ui, rows: &SizeRows<'_>, print: &mut PrintFields) {
    let unit = rows.field(ui, 169.0, tr("宽高显示单位："));
    size_combo(
        ui,
        unit,
        Id::unique("is-du"),
        &size_units()[..4],
        &mut print.display_unit,
        rows.m,
    );
    let density = rows.field(ui, 194.0, tr("打印分辨率显示单位："));
    size_combo(
        ui,
        density,
        Id::unique("is-dpu"),
        &print_units(),
        &mut print.display_density,
        rows.m,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_rebases_density_but_repeated_density_edits_do_not() {
        let doc = Document::new(100, 50, None).unwrap();
        let mut d = ImageSizeDialog::for_doc(&doc);
        d.print.input_unit = 0;
        d.print.dpi = 100.0;
        d.edit_length(true, 51.0, (100, 50), 100.0);
        assert_eq!(d.dpi_base, (51, 26, 100.0));
        d.edit_density(50.0);
        assert_eq!((d.width, d.height), (26, 13));
        d.edit_density(200.0);
        assert_eq!((d.width, d.height), (102, 52));
    }

    #[test]
    fn locked_percent_changes_only_density_and_honours_the_limit() {
        let doc = Document::new(100, 50, None).unwrap();
        let mut d = ImageSizeDialog::for_doc(&doc);
        d.lock_pixels = true;
        d.print.input_unit = 4;
        d.edit_length(false, 50.0, (100, 50), 120.0);
        assert_eq!(d.dpi_base, (100, 50, 240.0));
        d.edit_length(true, 0.01, (100, 50), 120.0);
        assert_eq!(d.dpi_base, (100, 50, 25400.0));
        d.reset_size((100, 50), 120.0);
        assert_eq!(d.dpi_base, (100, 50, 120.0));
        assert!(d.lock_pixels);
    }
}
