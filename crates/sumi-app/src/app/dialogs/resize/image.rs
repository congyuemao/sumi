use eframe::egui::{self, Id, Ui, pos2, vec2};
use sumi_core::command::{CanvasSizing, LengthUnit};
use sumi_core::resample::Mode;

use super::{before_after, pixel_side, print_units, size_combo, size_units};
use crate::app::dialogs::mode_label;
use crate::app::{App, PrintFields};
use crate::i18n::tr;
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::r;
use crate::ui::widgets::{self, DropItem};

impl App {
    pub(in crate::app::dialogs) fn image_size_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.doc.image_dlg.take() else {
            return;
        };
        let m = self.metrics;
        let s = m.scale;
        let q = |v: f32| (v * s).round();
        let doc = self.doc.editor.document();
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
            &m,
        );
        let u = super::unit_room(ctx, &m);
        let answer = dlg::show(
            ctx,
            "sumi-image-size",
            tr("图像大小"),
            vec2(
                418.0 + (e + u).max(super::before_after_room(ctx, &m)),
                423.0,
            ),
            true,
            &m,
            |ui, c| {
                let x = c.min.x + q(147.0 + e);
                let lr = c.min.x + q(141.0 + e);
                let h = q(21.0);
                let row = |ui: &Ui, y: f32, label: &str| {
                    dlg::label_right(ui, lr, c.min.y + y + h / 2.0, label, &m)
                };
                dlg::focus_once(ui, Id::unique("is-w"), 10);
                for (horizontal, top, original, id, label) in [
                    (true, 13.0, ow, "is-w", tr("宽度：")),
                    (false, 39.0, oh, "is-h", tr("高度：")),
                ] {
                    row(ui, q(top), label);
                    let px = if horizontal { d.width } else { d.height };
                    let rect = r(x, c.min.y + q(top), q(124.0), h);
                    // With pixel dimensions locked, the percentage compares the print
                    // size with its size at the original DPI, as in SAI 2.
                    let print_percent = d.lock_pixels && d.print.input_unit == 4;
                    let shown = if print_percent {
                        before.dpi / d.print.dpi.max(0.0001) * 100.0
                    } else {
                        f64::from(px) / d.print.scale(original)
                    };
                    let enabled = !d.lock_pixels || d.print.input_unit != 0;
                    let value = ui
                        .add_enabled_ui(enabled, |ui| {
                            d.print.length_box(ui, rect, Id::unique(id), shown, &m)
                        })
                        .inner;
                    if let Some(v) = value {
                        if d.lock_pixels {
                            let dpi = if print_percent {
                                before.dpi * 100.0 / v
                            } else {
                                f64::from(px)
                                    / (v * LengthUnit::ALL[d.print.input_unit].pixels_per_unit(1.0))
                            };
                            d.print.dpi = dpi.clamp(0.0001, 25400.0);
                        } else {
                            let side = pixel_side(v * d.print.scale(original));
                            if horizontal {
                                d.width = side;
                                if d.keep_ratio {
                                    d.height =
                                        pixel_side(f64::from(side) * f64::from(oh) / f64::from(ow));
                                }
                            } else {
                                d.height = side;
                                if d.keep_ratio {
                                    d.width =
                                        pixel_side(f64::from(side) * f64::from(ow) / f64::from(oh));
                                }
                            }
                        }
                        d.dpi_base = (d.width, d.height, d.print.dpi);
                    }
                }
                let ux = x + q(128.0);
                size_combo(
                    ui,
                    r(ux, c.min.y + q(26.0), q(104.0 + u), h),
                    Id::unique("is-unit"),
                    &size_units(),
                    &mut d.print.input_unit,
                    &m,
                );
                row(ui, q(67.0), tr("打印分辨率："));
                if let Some(dpi) = d.print.density_box(
                    ui,
                    r(x, c.min.y + q(67.0), q(124.0), h),
                    Id::unique("is-dpi"),
                    &m,
                ) {
                    if !d.lock_pixels && d.dpi_base.2 > 0.0 {
                        let ratio = dpi / d.dpi_base.2;
                        d.width = pixel_side(f64::from(d.dpi_base.0) * ratio);
                        d.height = pixel_side(f64::from(d.dpi_base.1) * ratio);
                    }
                    d.print.dpi = dpi;
                }
                size_combo(
                    ui,
                    r(ux, c.min.y + q(67.0), q(104.0 + u), h),
                    Id::unique("is-dpi-unit"),
                    &print_units(),
                    &mut d.print.input_density,
                    &m,
                );
                row(ui, q(96.0), tr("重新取样："));
                let modes: Vec<DropItem> = Mode::ALL
                    .iter()
                    .map(|md| DropItem::Text(mode_label(*md).into()))
                    .collect();
                let cur = Mode::ALL.iter().position(|md| *md == d.mode);
                if let Some(i) = widgets::combo(
                    ui,
                    r(x, c.min.y + q(96.0), q(232.0), h),
                    Id::unique("is-mode"),
                    mode_label(d.mode),
                    &modes,
                    cur,
                    !d.lock_pixels,
                    &m,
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
                    &m,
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
                    &m,
                );
                if lock.clicked() {
                    d.lock_pixels = !d.lock_pixels;
                }
                // Toggling either checkbox resets the draft dimensions and DPI, as in SAI 2.
                if resp.clicked() || lock.clicked() {
                    d.width = ow;
                    d.height = oh;
                    d.print.dpi = before.dpi;
                    d.dpi_base = (ow, oh, before.dpi);
                }
                row(ui, q(169.0), tr("宽高显示单位："));
                size_combo(
                    ui,
                    r(x, c.min.y + q(169.0), q(124.0), h),
                    Id::unique("is-du"),
                    &size_units()[..4],
                    &mut d.print.display_unit,
                    &m,
                );
                row(ui, q(194.0), tr("打印分辨率显示单位："));
                size_combo(
                    ui,
                    r(x, c.min.y + q(194.0), q(124.0), h),
                    Id::unique("is-dpu"),
                    &print_units(),
                    &mut d.print.display_density,
                    &m,
                );
                before_after(
                    ui,
                    c,
                    c.min.y + q(228.0),
                    (ow, oh, &before),
                    (d.width, d.height, &d.print),
                    &m,
                );
                dlg::ok_cancel(ui, c, &m)
            },
        );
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
