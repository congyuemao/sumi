use eframe::egui::{self, Id, Ui, vec2};
use sumi_core::command::{CanvasSizing, LengthUnit};
use sumi_core::{Anchor, Command};

use super::{before_after, pixel_side, print_units, size_combo, size_units};
use crate::app::{App, PrintFields};
use crate::i18n::{tr, trf};
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::{self, r};
use crate::ui::theme as t;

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
        let m = self.metrics;
        let s = m.scale;
        let q = |v: f32| (v * s).round();
        let doc = self.doc.editor.document();
        let (ow, oh) = (doc.width, doc.height);
        let before = PrintFields::for_doc(doc);
        let e = dlg::left_labels(
            ctx,
            &[tr("宽度："), tr("高度："), tr("打印分辨率："), tr("定位：")],
            115.0,
            &m,
        );
        let u = super::unit_room(ctx, &m);
        let grow = (e + u).max(super::before_after_room(ctx, &m));
        let answer = dlg::show(
            ctx,
            "sumi-canvas-size",
            tr("画布大小"),
            vec2(421.0 + grow, 420.0),
            true,
            &m,
            |ui, c| {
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
                    let active = d.extension == extension;
                    let h = q(if active { 25.0 } else { 19.0 });
                    // SAI's tab widths, wider for a longer label
                    let tab_w = q(if active { 55.0 } else { 40.0 })
                        .max((paint::text_width(ctx, label, m.font) + q(12.0)).ceil());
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
                        tab.center().x - paint::text_width(ctx, label, m.font) / 2.0,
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
                        d.extension = extension;
                    }
                    tab_x = tab.max.x + 1.0;
                }
                if d.extension {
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
                            field.center().x - paint::text_width(ctx, label, m.font) / 2.0,
                            field.top() - q(10.0),
                            label,
                            m.font,
                            t::TEXT,
                        );
                        let scale = LengthUnit::ALL
                            .get(d.edge_unit)
                            .map_or(f64::from(original) / 100.0, |unit| {
                                unit.pixels_per_unit(before.dpi.max(0.0001))
                            });
                        let changed = dlg::text_box(
                            ui,
                            field,
                            Id::unique(id),
                            &mut d.edge_text[i],
                            false,
                            &m,
                        )
                        .changed();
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
                        &m,
                    );
                    if previous_unit != d.edge_unit {
                        for (i, original) in [ow, oh, ow, oh].into_iter().enumerate() {
                            if edge_value(&d.edge_text[i]).is_some() {
                                let scale = LengthUnit::ALL
                                    .get(d.edge_unit)
                                    .map_or(f64::from(original) / 100., |unit| {
                                        unit.pixels_per_unit(before.dpi.max(0.0001))
                                    });
                                let decimals = if d.edge_unit == 0 { 0 } else { 3 };
                                d.edge_text[i] =
                                    format!("{:.decimals$}", f64::from(d.edges[i]) / scale);
                            }
                        }
                    }
                    let [left, top, right, bottom] = d.edges;
                    if d.edge_text.iter().all(|s| edge_value(s).is_some())
                        && let Some((w, h)) = doc.extended_canvas_size(left, top, right, bottom)
                    {
                        before_after(
                            ui,
                            c,
                            c.min.y + q(221.0),
                            (ow, oh, &before),
                            (w, h, &before),
                            &m,
                        );
                        return dlg::ok_cancel(ui, c, &m);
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
                    return dlg::footer(ui, c, &m, &[(tr("确定"), false), (tr("取消"), true)])
                        .map(|_| Answer::Cancel);
                }
                let x = c.min.x + q(129.0 + e);
                let lr = c.min.x + q(123.0 + e);
                let h = q(21.0);
                let row = |ui: &Ui, y: f32, label: &str| {
                    dlg::label_right(ui, lr, c.min.y + y + h / 2.0, label, &m)
                };
                dlg::focus_once(ui, Id::unique("cs-w"), 10);
                for (horizontal, top, original, id, label) in [
                    (true, 59.0, ow, "cs-w", tr("宽度：")),
                    (false, 85.0, oh, "cs-h", tr("高度：")),
                ] {
                    row(ui, q(top), label);
                    let px = if horizontal { d.width } else { d.height };
                    let rect = r(x, c.min.y + q(top), q(84.0), h);
                    let value = d.print.length_box(
                        ui,
                        rect,
                        Id::unique(id),
                        f64::from(px) / d.print.scale(original),
                        &m,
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
                let ux = x + q(88.0);
                if size_combo(
                    ui,
                    r(ux, c.min.y + q(72.0), q(104.0 + u), h),
                    Id::unique("cs-unit"),
                    &size_units(),
                    &mut d.print.input_unit,
                    &m,
                ) && d.print.input_unit < 4
                {
                    d.print.display_unit = d.print.input_unit;
                }
                row(ui, q(111.0), tr("打印分辨率："));
                if let Some(dpi) = d.print.density_box(
                    ui,
                    r(x, c.min.y + q(111.0), q(84.0), h),
                    Id::unique("cs-dpi"),
                    &m,
                ) {
                    d.print.dpi = dpi;
                }
                if size_combo(
                    ui,
                    r(ux, c.min.y + q(111.0), q(104.0 + u), h),
                    Id::unique("cs-dpi-unit"),
                    &print_units(),
                    &mut d.print.input_density,
                    &m,
                ) {
                    d.print.display_density = d.print.input_density;
                }
                dlg::label_right(ui, lr, c.min.y + q(138.0) + h / 2.0, tr("定位："), &m);
                let (ax, ay) = d.anchor.grid();
                let sel = (ay * 3 + ax) as usize;
                if let Some(i) = dlg::anchor_grid(
                    ui,
                    r(x, c.min.y + q(138.0), q(77.0), q(77.0)),
                    sel,
                    Id::unique("cs-anchor"),
                ) {
                    d.anchor = ANCHORS[i];
                }
                before_after(
                    ui,
                    c,
                    c.min.y + q(221.0),
                    (ow, oh, &before),
                    (d.width, d.height, &d.print),
                    &m,
                );
                dlg::ok_cancel(ui, c, &m)
            },
        );
        if answer.is_some() {
            dlg::reset_focus(ctx, &[Id::unique("cs-w")]);
        }
        match answer {
            Some(Answer::Ok) if d.extension => {
                let [left, top, right, bottom] = d.edges;
                if d.edge_text.iter().any(|s| edge_value(s).is_none())
                    || doc.extended_canvas_size(left, top, right, bottom).is_none()
                {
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

fn edge_value(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}
