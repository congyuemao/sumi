//! Pen-layer vectorization controls.

use crate::app::App;
use crate::app::pen::PenTool;
use crate::i18n::tr;
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets::{self, DropItem};
use eframe::egui::{Id, Ui, pos2};

impl App {
    /// 矢量化 (pen layer): the tolerance of the curve fit and whether
    /// pressure points are made. Returns the new y.
    pub(super) fn vectorize_rows(
        &mut self,
        ui: &mut Ui,
        x0: f32,
        y: f32,
        w: f32,
        brush: &mut sumi_core::BrushParams,
    ) -> f32 {
        let m = self.metrics;
        let s = m.scale;
        let mut y = y;
        let p = ui.painter().clone();
        let bh = (15.0 * s).round();
        let lx = x0 + (3.0 * s).round();
        let bar_x = x0 + (94.0 * s).round();
        let bar_w = w - (94.0 * s).round() - (3.0 * s).round();
        let tool = self.pen.tool;
        if tool == PenTool::Eraser {
            use crate::app::pen::EraseTarget;
            use crate::ui::dialog::{radio, radio_lines};
            use sumi_core::linework::EraseExtent;

            // As in SAI 2, the scope and extent labels head the two columns.
            // The four crossing sources form a 2-by-2 grid.
            let row = (20.0 * s).round();
            let rx = lx + w * 0.5;
            paint::text_at(&p, lx, y + row / 2.0, tr("擦除目标"), m.font, t::TEXT);
            for (value, label) in [
                (EraseTarget::Current, tr("当前图层")),
                (EraseTarget::Group, tr("同组图层")),
                (EraseTarget::All, tr("所有图层")),
            ] {
                if radio(
                    ui,
                    pos2(rx, y),
                    label,
                    self.pen.erase_target == value,
                    true,
                    Id::unique(("pen-erase-target", label)),
                    &m,
                )
                .0
                {
                    self.pen.erase_target = value;
                }
                y += row;
            }
            paint::text_at(&p, lx, y + row / 2.0, tr("扩大擦除"), m.font, t::TEXT);
            for (value, label) in [
                (EraseExtent::Touched, tr("无")),
                (EraseExtent::Intersection, tr("到交点")),
                (EraseExtent::Whole, tr("整条线")),
            ] {
                if radio(
                    ui,
                    pos2(rx, y),
                    label,
                    self.pen.erase_extent == value,
                    true,
                    Id::unique(("pen-erase-extent", label)),
                    &m,
                )
                .0
                {
                    self.pen.erase_extent = value;
                }
                y += row;
            }
            paint::text_at(&p, lx, y + row / 2.0, tr("交点取样来源"), m.font, t::TEXT);
            y += row;
            let enabled = self.pen.erase_extent == EraseExtent::Intersection;
            for (i, (value, label)) in [
                (None, tr("擦除目标")),
                (Some(EraseTarget::Current), tr("当前图层")),
                (Some(EraseTarget::Group), tr("同组图层")),
                (Some(EraseTarget::All), tr("所有图层")),
            ]
            .into_iter()
            .enumerate()
            {
                let x = if i % 2 == 0 { lx } else { rx };
                // the left column's labels end before the right column
                let room = if i % 2 == 0 {
                    rx - lx - ((17.0 + 4.0 + 4.0) * s).round()
                } else {
                    f32::INFINITY
                };
                if radio_lines(
                    ui,
                    pos2(x, y),
                    label,
                    self.pen.intersection_source == value,
                    enabled,
                    Id::unique(("pen-erase-source", label)),
                    &m,
                    room,
                    1,
                )
                .0 && enabled
                {
                    self.pen.intersection_source = value;
                }
                if i % 2 == 1 {
                    y += row;
                }
            }
            return y + (6.0 * s).round();
        }
        if !matches!(tool, PenTool::Pen | PenTool::Curve | PenTool::Polyline) {
            return y;
        }
        // 图层纸张质感的影响 (shows when the layer's paper is set to 应用到钢笔线)
        paint::text_at(&p, lx, y + bh / 2.0, tr("纸张质感影响"), m.font, t::TEXT);
        let pv = self.pen.paper;
        if let Some(f) = widgets::value_bar(
            ui,
            r(bar_x, y, bar_w, bh),
            Id::unique("sumi-pen-paper"),
            pv,
            &format!("{:.0}%", pv * 100.0),
            true,
            &m,
        ) {
            self.pen.paper = (f * 100.0).round() / 100.0;
        }
        y += (20.0 * s).round();
        let head = r(x0, y, w, (17.0 * s).round());
        if widgets::section_header(
            ui,
            head,
            tr("矢量化"),
            !self.tool_ui.vector_closed,
            Id::unique("sumi-vectorize"),
            &m,
        ) {
            self.tool_ui.vector_closed = !self.tool_ui.vector_closed;
        }
        y = head.max.y + (4.0 * s).round();
        if self.tool_ui.vector_closed {
            return y;
        }
        if matches!(tool, PenTool::Pen | PenTool::Curve) {
            use sumi_core::linework::PenCurve;
            let curves = [PenCurve::Normal, PenCurve::Bezier, PenCurve::Ver1];
            let labels = [tr("普通"), tr("贝塞尔曲线"), tr("Ver.1 兼容")];
            let selected = curves
                .iter()
                .position(|&c| c == self.pen_curve())
                .unwrap_or(0);
            let items: Vec<_> = labels.iter().map(|s| DropItem::Text((*s).into())).collect();
            paint::text_at(
                &p,
                lx,
                y + m.combo_h / 2.0,
                tr("曲线的方式"),
                m.font,
                t::TEXT,
            );
            if let Some(k) = widgets::combo(
                ui,
                r(bar_x, y, bar_w, m.combo_h),
                Id::unique("sumi-pen-curve"),
                labels[selected],
                &items,
                Some(selected),
                self.pen.mode != crate::app::pen::PenMode::Ver1,
                &m,
            ) {
                self.pen.curve = curves[k];
            }
            y += m.combo_h + (4.0 * s).round();
        }
        if tool != PenTool::Pen {
            return y;
        }
        paint::text_at(
            &p,
            x0 + (3.0 * s).round(),
            y + bh / 2.0,
            tr("容差"),
            m.font,
            t::TEXT,
        );
        // 0.1 … 10 px
        let tol = self.pen.tolerance;
        if let Some(f) = widgets::value_bar(
            ui,
            r(bar_x, y, bar_w, bh),
            Id::unique("sumi-pen-tol"),
            (tol - 0.1) / 9.9,
            &format!("{tol:.1}px"),
            true,
            &m,
        ) {
            self.pen.tolerance = ((0.1 + f * 9.9) * 10.0).round() / 10.0;
        }
        y += (20.0 * s).round();
        // check_box returns its width; rows step by the box height
        let box_row = (15.0 * s).round() + (4.0 * s).round();
        let (resp, _) = widgets::check_box(
            ui,
            pos2(x0 + (3.0 * s).round(), y),
            tr("生成笔压控制点"),
            self.pen.pressure_points,
            true,
            Id::unique("sumi-pen-pp"),
            &m,
        );
        if resp.clicked() {
            self.pen.pressure_points = !self.pen.pressure_points;
        }
        y += box_row;
        let (resp, _) = widgets::check_box(
            ui,
            pos2(x0 + (3.0 * s).round(), y),
            tr("画面上的容差"),
            self.pen.tolerance_screen,
            true,
            Id::unique("sumi-pen-tol-screen"),
            &m,
        );
        if resp.clicked() {
            self.pen.tolerance_screen = !self.pen.tolerance_screen;
        }
        y += box_row;
        // The range bar sits on this row: the label wraps before it.
        let label_x = x0 + (3.0 * s).round() + box_row;
        let (resp, size) = widgets::check_box_lines(
            ui,
            pos2(x0 + (3.0 * s).round(), y),
            tr("消除线尾"),
            self.pen.trim_hooks,
            true,
            Id::unique("sumi-pen-trim"),
            &m,
            bar_x - (4.0 * s).round() - label_x,
            2,
        );
        let h = size.y;
        if resp.clicked() {
            self.pen.trim_hooks = !self.pen.trim_hooks;
        }
        if self.shape_layer() {
            return y + h + (6.0 * s).round();
        }
        let range = brush.details.anti_hook.unwrap_or(6);
        if let Some(f) = widgets::value_bar(
            ui,
            r(bar_x, y, bar_w, bh),
            Id::unique("sumi-pen-hook-range"),
            f32::from(range) / 10.0,
            &format!("{range} px"),
            self.pen.trim_hooks,
            &m,
        ) {
            brush.details.anti_hook = Some((f * 10.0).round() as u8);
        }
        y + h + (6.0 * s).round()
    }
}
