//! Canvas dimensions and edge offsets are independent drafts within one
//! dialog. Only the active tab is validated and applied on confirmation.

use eframe::egui::{self, Id, Ui, vec2};
use sumi_core::command::{CanvasSizing, LengthUnit};
use sumi_core::{Anchor, Command};

use super::{before_after, pixel_side, print_units, size_combo, size_units};
use crate::app::{App, CanvasSizeDialog, PrintFields};
use crate::i18n::{tr, trf};
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use sumi_core::Document;

const ANCHORS: [Anchor; 9] = [
    Anchor::TopLeft,
    Anchor::Top,
    Anchor::TopRight,
    Anchor::Left,
    Anchor::Center,
    Anchor::Right,
    Anchor::BottomLeft,
    Anchor::Bottom,
    Anchor::BottomRight,
];

impl App {
    pub(in crate::app::dialogs) fn canvas_size_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.doc.canvas_dlg.take() else {
            return;
        };
        let doc = self.doc.editor.document();
        let answer = show(ctx, &self.metrics, doc, &mut d);
        if answer.is_some() {
            dlg::reset_focus(ctx, &[Id::unique("cs-w")]);
        }
        match answer {
            Some(Answer::Ok) if d.extension => {
                let [left, top, right, bottom] = d.edges;
                // Enter can answer OK even when the footer button is disabled.
                // Keep the draft open and leave the document untouched then.
                if d.extended_size(doc).is_none() {
                    self.doc.canvas_dlg = Some(d);
                } else if d.edges != [0; 4] {
                    self.apply(Command::ExtendCanvas {
                        left,
                        top,
                        right,
                        bottom,
                    });
                }
            }
            Some(Answer::Ok) => {
                let size = CanvasSizing::Resize {
                    width: d.width,
                    height: d.height,
                    anchor: d.anchor,
                };
                self.commit_canvas_size(size, &d.print);
            }
            Some(Answer::Cancel) => {}
            None => self.doc.canvas_dlg = Some(d),
        }
    }
}

impl CanvasSizeDialog {
    fn extended_size(&self, doc: &Document) -> Option<(u32, u32)> {
        // A partial edit leaves the last valid pixel count in edges.
        // Check the text as well before using that cached count.
        if self.edge_text.iter().any(|s| edge_value(s).is_none()) {
            return None;
        }
        let [left, top, right, bottom] = self.edges;
        doc.extended_canvas_size(left, top, right, bottom)
    }

    fn edge_scale(&self, original: u32, dpi: f64) -> f64 {
        LengthUnit::ALL
            .get(self.edge_unit)
            .map_or(f64::from(original) / 100.0, |unit| {
                unit.pixels_per_unit(dpi.max(0.0001))
            })
    }

    fn reformat_edges(&mut self, doc: &Document, dpi: f64) {
        // Unit changes format the rounded pixels. Preserve any invalid text
        // so switching units cannot turn an invalid edit into a valid one.
        for (i, original) in [doc.width, doc.height, doc.width, doc.height]
            .into_iter()
            .enumerate()
        {
            if edge_value(&self.edge_text[i]).is_some() {
                let scale = self.edge_scale(original, dpi);
                let decimals = if self.edge_unit == 0 { 0 } else { 3 };
                self.edge_text[i] = format!("{:.decimals$}", f64::from(self.edges[i]) / scale);
            }
        }
    }
}

fn edge_value(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn show(
    ctx: &egui::Context,
    m: &t::Metrics,
    doc: &Document,
    d: &mut CanvasSizeDialog,
) -> Option<Answer> {
    let before = PrintFields::for_doc(doc);
    let e = dlg::left_labels(
        ctx,
        &[tr("宽度："), tr("高度："), tr("打印分辨率："), tr("定位：")],
        115.0,
        m,
    );
    let u = super::unit_room(ctx, m);
    let grow = (e + u).max(super::before_after_room(ctx, m));
    dlg::show(
        ctx,
        "sumi-canvas-size",
        tr("画布大小"),
        vec2(421.0 + grow, 420.0),
        true,
        m,
        |ui, c| {
            // A tab click switches the controls below in this same Ui and frame.
            tabs(ui, c, m, grow, &mut d.extension);
            if d.extension {
                extension(ui, c, m, d, doc, &before)
            } else {
                let rows = SizeRows::new(c, m, 123.0 + e, 129.0 + e, 84.0, u);
                dimensions(ui, &rows, d, doc, &before)
            }
        },
    )
}

fn tabs(ui: &mut Ui, c: egui::Rect, m: &t::Metrics, grow: f32, active_tab: &mut bool) {
    let q = |v: f32| (v * m.scale).round();
    let p = ui.painter().clone();
    let panel = r(
        c.min.x + q(8.0),
        c.min.y + q(32.0),
        q(398.0 + grow),
        q(316.0),
    );
    paint::fill(&p, panel.expand(2.0), egui::Color32::from_gray(0xf4));
    paint::fill(&p, panel.expand(1.0), egui::Color32::from_gray(0xee));
    paint::fill(&p, panel, t::PANEL);
    paint::frame(&p, panel, egui::Color32::from_gray(0xa7));
    let mut tab_x = panel.min.x + q(4.0);
    for (extension, label, id) in [
        (false, tr("尺寸"), "cs-size"),
        (true, tr("扩展"), "cs-extend"),
    ] {
        let active = *active_tab == extension;
        let h = q(if active { 25.0 } else { 19.0 });
        // SAI's tab widths, wider for a longer label
        let tab_w = q(if active { 55.0 } else { 40.0 })
            .max((paint::text_width(ui.ctx(), label, m.font) + q(12.0)).ceil());
        let tab = r(tab_x, panel.min.y - h + 1.0, tab_w, h);
        paint::fill(
            &p,
            tab,
            if active {
                t::PANEL
            } else {
                egui::Color32::from_gray(0xee)
            },
        );
        paint::frame(
            &p,
            tab,
            egui::Color32::from_gray(if active { 0xa7 } else { 0xb8 }),
        );
        if active {
            paint::fill(
                &p,
                r(tab.min.x + 1.0, tab.max.y - 1.0, tab.width() - 2.0, 1.0),
                t::PANEL,
            );
        }
        paint::text_at(
            &p,
            tab.center().x - paint::text_width(ui.ctx(), label, m.font) / 2.0,
            tab.center().y,
            label,
            m.font,
            if active {
                egui::Color32::from_rgb(0xc0, 0x60, 0x40)
            } else {
                t::TEXT
            },
        );
        if ui
            .interact(tab, Id::unique(id), egui::Sense::click())
            .clicked()
        {
            *active_tab = extension;
        }
        tab_x = tab.max.x + 1.0;
    }
}

fn extension(
    ui: &mut Ui,
    c: egui::Rect,
    m: &t::Metrics,
    d: &mut CanvasSizeDialog,
    doc: &Document,
    before: &PrintFields,
) -> Option<Answer> {
    let q = |v: f32| (v * m.scale).round();
    let p = ui.painter().clone();
    let (ow, oh) = (doc.width, doc.height);
    // Place the top, left, right and bottom fields around the unit selector, as in SAI 2.
    paint::text_at(
        &p,
        c.min.x + q(24.0),
        c.min.y + q(53.0),
        tr("请输入各边的扩展量，负值表示裁剪。"),
        m.font,
        t::TEXT,
    );
    for (i, id, label, x, y, original) in [
        (0, "cs-left", tr("左"), 45.0, 132.0, ow),
        (1, "cs-top", tr("上"), 166.0, 87.0, oh),
        (2, "cs-right", tr("右"), 287.0, 132.0, ow),
        (3, "cs-bottom", tr("下"), 166.0, 179.0, oh),
    ] {
        let field = r(c.min.x + q(x), c.min.y + q(y), q(80.0), q(21.0));
        paint::text_at(
            &p,
            field.center().x - paint::text_width(ui.ctx(), label, m.font) / 2.0,
            field.top() - q(10.0),
            label,
            m.font,
            t::TEXT,
        );
        let scale = d.edge_scale(original, before.dpi);
        let changed =
            dlg::text_box(ui, field, Id::unique(id), &mut d.edge_text[i], false, m).changed();
        if changed && let Some(v) = edge_value(&d.edge_text[i]) {
            d.edges[i] = (v * scale).round() as i32;
        }
    }
    let previous_unit = d.edge_unit;
    size_combo(
        ui,
        r(c.min.x + q(156.0), c.min.y + q(132.0), q(100.0), q(21.0)),
        Id::unique("cs-edge-unit"),
        &size_units(),
        &mut d.edge_unit,
        m,
    );
    if previous_unit != d.edge_unit {
        d.reformat_edges(doc, before.dpi);
    }
    if let Some((w, h)) = d.extended_size(doc) {
        before_after(
            ui,
            c,
            c.min.y + q(221.0),
            (ow, oh, before),
            (w, h, before),
            m,
        );
        return dlg::ok_cancel(ui, c, m);
    }
    paint::text_at(
        &p,
        c.min.x + q(18.0),
        c.min.y + q(246.0),
        &trf(
            "每边调整量须在 ±999999 像素内，结果宽高须在 1 至 {max} 像素内。",
            &[("max", &sumi_core::document::MAX_SIDE)],
        ),
        m.font,
        t::TEXT,
    );
    dlg::footer(ui, c, m, &[(tr("确定"), false), (tr("取消"), true)]).map(|_| Answer::Cancel)
}

/// Both size dialogs align labels, values and unit selectors this way.
/// Keep each offset rounded separately at fractional interface scales.
pub(super) struct SizeRows<'a> {
    pub c: egui::Rect,
    pub m: &'a t::Metrics,
    pub x: f32,
    pub h: f32,
    label_right: f32,
    width: f32,
    unit_width: f32,
}

impl<'a> SizeRows<'a> {
    pub(super) fn new(
        c: egui::Rect,
        m: &'a t::Metrics,
        label: f32,
        field: f32,
        width: f32,
        unit_extra: f32,
    ) -> Self {
        let q = |v: f32| (v * m.scale).round();
        Self {
            c,
            m,
            x: c.min.x + q(field),
            h: q(21.0),
            label_right: c.min.x + q(label),
            width,
            unit_width: q(104.0 + unit_extra),
        }
    }

    pub(super) fn field(&self, ui: &Ui, y: f32, label: &str) -> egui::Rect {
        let top = self.c.min.y + (y * self.m.scale).round();
        dlg::label_right(ui, self.label_right, top + self.h / 2.0, label, self.m);
        r(self.x, top, (self.width * self.m.scale).round(), self.h)
    }

    pub(super) fn unit(
        &self,
        ui: &mut Ui,
        y: f32,
        id: &str,
        items: &[&str],
        selected: &mut usize,
    ) -> bool {
        let q = |v: f32| (v * self.m.scale).round();
        let rect = r(
            self.x + q(self.width + 4.0),
            self.c.min.y + q(y),
            self.unit_width,
            self.h,
        );
        size_combo(ui, rect, Id::unique(id), items, selected, self.m)
    }
}

fn dimensions(
    ui: &mut Ui,
    rows: &SizeRows<'_>,
    d: &mut CanvasSizeDialog,
    doc: &Document,
    before: &PrintFields,
) -> Option<Answer> {
    let SizeRows { c, m, .. } = *rows;
    let (ow, oh) = (doc.width, doc.height);
    let q = |v: f32| (v * m.scale).round();
    dlg::focus_once(ui, Id::unique("cs-w"), 10);
    for (horizontal, top, original, id, label) in [
        (true, 59.0, ow, "cs-w", tr("宽度：")),
        (false, 85.0, oh, "cs-h", tr("高度：")),
    ] {
        let rect = rows.field(ui, top, label);
        let px = if horizontal { d.width } else { d.height };
        let value = d.print.length_box(
            ui,
            rect,
            Id::unique(id),
            f64::from(px) / d.print.scale(original),
            m,
        );
        if let Some(v) = value {
            let side = pixel_side(v * d.print.scale(original));
            if horizontal {
                d.width = side;
            } else {
                d.height = side;
            }
        }
    }
    // Canvas size mirrors physical input units to the display units.
    // Percent has no display-unit counterpart.
    if rows.unit(ui, 72.0, "cs-unit", &size_units(), &mut d.print.input_unit)
        && d.print.input_unit < 4
    {
        d.print.display_unit = d.print.input_unit;
    }
    let density = rows.field(ui, 111.0, tr("打印分辨率："));
    if let Some(dpi) = d.print.density_box(ui, density, Id::unique("cs-dpi"), m) {
        d.print.dpi = dpi;
    }
    if rows.unit(
        ui,
        111.0,
        "cs-dpi-unit",
        &print_units(),
        &mut d.print.input_density,
    ) {
        d.print.display_density = d.print.input_density;
    }
    let anchor = rows.field(ui, 138.0, tr("定位："));
    let (ax, ay) = d.anchor.grid();
    let sel = (ay * 3 + ax) as usize;
    if let Some(i) = dlg::anchor_grid(
        ui,
        r(anchor.min.x, anchor.min.y, q(77.0), q(77.0)),
        sel,
        Id::unique("cs-anchor"),
    ) {
        d.anchor = ANCHORS[i];
    }
    before_after(
        ui,
        c,
        c.min.y + q(221.0),
        (ow, oh, before),
        (d.width, d.height, &d.print),
        m,
    );
    dlg::ok_cancel(ui, c, m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_edges_use_their_own_axis_and_preserve_invalid_text() {
        let doc = Document::new(200, 50, None).unwrap();
        let mut d = CanvasSizeDialog::for_doc(&doc);
        d.edges = [10, 10, -10, 0];
        d.edge_text[3] = "-".into();
        d.edge_unit = 4;
        d.reformat_edges(&doc, 96.0);
        assert_eq!(d.edge_text, ["5.000", "20.000", "-5.000", "-"]);
        assert_eq!(d.extended_size(&doc), None);
        d.edge_text[3] = "0".into();
        assert_eq!(d.extended_size(&doc), Some((200, 60)));
    }

    #[test]
    fn invalid_edge_values_do_not_fall_back_to_the_previous_size() {
        let doc = Document::new(20, 20, None).unwrap();
        let mut d = CanvasSizeDialog::for_doc(&doc);
        d.edge_text[0] = "NaN".into();
        assert!(d.extended_size(&doc).is_none());
        d.edge_text[0] = "-20".into();
        d.edges[0] = -20;
        assert!(d.extended_size(&doc).is_none());
    }
}
