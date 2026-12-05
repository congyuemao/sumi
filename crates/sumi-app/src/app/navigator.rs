//! The navigator panel as in SAI 2: a preview of the whole canvas with the
//! current view outlined (press or drag in it to move the view there), and
//! the 缩放比例 / 显示角度 rows with their −/+/reset buttons.
//!
//! 100 % geometry (from SAI): preview box 3 px below the column top,
//! 1-px frame and 2 px of space around the picture; rows of 19 px, 23 apart,
//! starting 3 px under the box; buttons 19×19, 2 apart, flush right.

use eframe::egui::{self, Color32, Id, Pos2, Sense, Ui};

use super::layout::Focus;
use super::{App, DragSlot};
use crate::canvas::View;
use crate::i18n::tr;
use crate::ui::icons::Icon;
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets::{self, Glyph};

/// The zoom slider spans 2^-6 … 2^6 (1.56 % … 6400 %) on a log scale,
/// 100 % in the middle (SAI's own mapping was not measured).
const ZOOM_LOG2: f32 = 6.0;

/// Uncommitted pixels shown by CPU views, including filtered or brushed tiles.
pub(super) fn display_preview<'a>(
    stroke: Option<&'a super::ActiveStroke>,
    filter: Option<&'a super::filters::FilterDialog>,
    other: Option<sumi_core::StrokePreview<'a>>,
) -> Option<sumi_core::StrokePreview<'a>> {
    stroke
        .filter(|s| s.target != sumi_core::Target::Selection)
        .map(|s| s.builder.preview(s.layer))
        .or_else(|| {
            filter
                .and_then(|f| f.preview.as_ref())
                .map(|p| p.as_stroke_preview())
        })
        .or(other)
}

impl App {
    /// Draw the navigator from `top` in the column `x0..x0+w`; returns the
    /// bottom of its last row.
    pub fn navigator(&mut self, ui: &mut Ui, x0: f32, top: f32, w: f32, nav_h: f32) -> f32 {
        let m = self.metrics;
        let s = m.scale;
        let preview = r(x0, top, w, nav_h);
        let p = ui.painter().clone();
        self.focus_hit.push((Focus::Navigator, preview));
        paint::sai_box(
            &p,
            preview,
            &paint::BoxStyle {
                fill: t::PANEL,
                ..paint::SUNKEN
            },
        );
        if self.focus == Focus::Navigator {
            paint::focus_frame(&p, preview);
        }
        let inner = preview.shrink(3.0);
        paint::fill(&p, inner, t::CANVAS_OUTSIDE);
        let doc = self.doc.editor.document();
        let (dw, dh) = (doc.width, doc.height);
        let mut nav = View::default();
        nav.fit(inner, dw, dh);
        let clip = p.with_clip_rect(inner);
        let region = crate::canvas::ViewRegion::new(doc, inner, &nav, ui.ctx().pixels_per_point());
        let overlay = display_preview(
            self.doc.drag.stroke(),
            self.filter.as_ref(),
            super::canvas_view::layer_preview(
                self.doc.drag.move_drag(),
                &self.doc.transform,
                &self.doc.grad,
            ),
        );
        self.doc.tiles.ensure_reduced(
            ui.ctx(),
            doc,
            self.doc.editor.state_id(),
            overlay.as_ref(),
            region,
            None,
        );
        self.doc.tiles.paint_reduced(&clip, inner, &nav, doc, None);
        // the view: the canvas area's corners mapped into the preview
        let area = self.canvas_area;
        if area.is_positive() && (!self.ui_cfg.hide_nav_frame || ui.rect_contains_pointer(inner)) {
            let corners: Vec<Pos2> = [
                area.left_top(),
                area.right_top(),
                area.right_bottom(),
                area.left_bottom(),
            ]
            .iter()
            .map(|&c| nav.to_screen(inner, self.view.to_canvas(area, c)))
            .collect();
            let stroke = egui::Stroke::new(1.0, Color32::from_gray(0x7f));
            for i in 0..4 {
                clip.line_segment([corners[i], corners[(i + 1) % 4]], stroke);
            }
        }
        let resp = ui.interact(
            inner,
            Id::unique("sumi-nav-preview"),
            Sense::click_and_drag(),
        );
        if (resp.is_pointer_button_down_on() || resp.dragged())
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let c = nav.to_canvas(inner, pos);
            self.view.center_on(area, c);
            self.auto_fit = false;
        }

        // 缩放比例 / 显示角度
        let btn = m.panel_btn;
        let gap = 2.0;
        let buttons_w = 3.0 * btn + 2.0 * gap;
        let row_h = btn;
        let slider_x = x0 + (4.0 * s).round();
        let slider_w = w - (buttons_w + (7.0 * s).round()) - (4.0 * s).round();
        let mut y = preview.max.y + (3.0 * s).round();
        let bx = preview.max.x - buttons_w;
        let icons = self.icons.take();

        let zoom = self.view.zoom;
        let frac = ((zoom.log2() + ZOOM_LOG2) / (2.0 * ZOOM_LOG2)).clamp(0.0, 1.0);
        let text = format!("{}%", super::chrome::fmt_percent(zoom * 100.0));
        if let Some(f) = widgets::tri_slider(
            ui,
            r(slider_x, y, slider_w, row_h),
            Id::unique("sumi-nav-zoom"),
            tr("缩放比例"),
            &text,
            frac,
            &m,
        ) {
            let z = 2f32.powf(f * 2.0 * ZOOM_LOG2 - ZOOM_LOG2);
            self.view.set_zoom(
                area,
                z.clamp(crate::canvas::MIN_ZOOM, crate::canvas::MAX_ZOOM),
            );
            self.auto_fit = false;
        }
        let id = |n: &str| Id::unique(("sumi-nav", n.to_owned()));
        if widgets::dark_glyph_button(ui, r(bx, y, btn, btn), Glyph::Minus, true, id("out"))
            .clicked()
        {
            self.zoom_step(false);
        }
        if widgets::dark_glyph_button(
            ui,
            r(bx + btn + gap, y, btn, btn),
            Glyph::Plus,
            true,
            id("in"),
        )
        .clicked()
        {
            self.zoom_step(true);
        }
        if widgets::dark_glyph_button(
            ui,
            r(bx + 2.0 * (btn + gap), y, btn, btn),
            Glyph::Square,
            true,
            id("z1"),
        )
        .clicked()
        {
            self.zoom_to(1.0);
        }

        y += row_h + (4.0 * s).round();
        let deg = self.view.angle.to_degrees();
        let frac = ((deg + 180.0) / 360.0).clamp(0.0, 1.0);
        if let Some(f) = widgets::tri_slider(
            ui,
            r(slider_x, y, slider_w, row_h),
            Id::unique("sumi-nav-angle"),
            tr("显示角度"),
            &format!("{deg:.0}°"),
            frac,
            &m,
        ) {
            let d = (f * 360.0 - 180.0).round();
            self.view.set_angle(area, d.to_radians());
            self.auto_fit = false;
        }
        let step = std::f32::consts::PI / 12.0;
        if let Some(icons) = &icons {
            if widgets::dark_icon_button(
                ui,
                icons,
                r(bx, y, btn, btn),
                Icon::RotateCcw,
                true,
                id("ccw"),
            )
            .clicked()
            {
                self.view.rotate_at(area, area.center(), -step);
                self.auto_fit = false;
            }
            if widgets::dark_icon_button(
                ui,
                icons,
                r(bx + btn + gap, y, btn, btn),
                Icon::RotateCw,
                true,
                id("cw"),
            )
            .clicked()
            {
                self.view.rotate_at(area, area.center(), step);
                self.auto_fit = false;
            }
        }
        if widgets::dark_glyph_button(
            ui,
            r(bx + 2.0 * (btn + gap), y, btn, btn),
            Glyph::Square,
            true,
            id("a0"),
        )
        .clicked()
        {
            self.view.set_angle(area, 0.0);
        }
        self.icons = icons;
        y + row_h
    }
}
