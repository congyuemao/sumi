use eframe::egui::{self, Color32, Id, Rect, Sense, TextureOptions, Ui, pos2, vec2};

use super::{App, Drag, RoundPx};
use crate::ui::color::{self as col, c32};
use crate::ui::config::HsvMode;
use crate::ui::paint::{self, BoxStyle, px, r};
use crate::ui::theme as t;

impl App {
    /// The hue ring with the saturation / value square in it.
    pub(super) fn wheel(&mut self, ui: &mut Ui, x0: f32, y: f32, w: f32) -> f32 {
        let m = self.metrics;
        let s = m.scale;
        let ctx = ui.ctx().clone();
        let d = (166.0 * s).round() as usize;
        let band = (17.0 * s).round();
        let wheel = r((x0 + (w - d as f32) / 2.0).round(), y, d as f32, d as f32);
        if self.color_ui.ring.as_ref().is_none_or(|(n, _)| *n != d) {
            let tex = ctx.load_texture(
                "sumi-hue-ring",
                col::ring_image(d, band),
                TextureOptions::NEAREST,
            );
            self.color_ui.ring = Some((d, tex));
        }
        let ring = self.color_ui.ring.as_ref().map(|(_, t)| t.id());
        let sq_outer = (90.0 * s).round();
        let sq_in = sq_outer - 4.0;
        let sq = Rect::from_center_size(wheel.center(), vec2(sq_outer, sq_outer)).round_px();
        let inner = sq.shrink(2.0);
        let (hue, sat, val) = self.color_components();
        let mode = self.ui_cfg.hsv_mode;
        let n = sq_in as usize;
        let key = (n, (hue * 4.0).round() as i32, mode);
        if self
            .color_ui
            .sv
            .as_ref()
            .is_none_or(|(cached, _)| *cached != key)
        {
            let tex = ctx.load_texture(
                "sumi-sv",
                col::sv_image(n, hue, mode),
                TextureOptions::LINEAR,
            );
            self.color_ui.sv = Some((key, tex));
        }
        let sv_tex = self.color_ui.sv.as_ref().map(|(_, t)| t.id());
        let p = ui.painter().clone();
        let full_uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        if let Some(t) = ring {
            p.image(t, wheel, full_uv, Color32::WHITE);
        }
        paint::frame(&p, sq, Color32::from_gray(0xac));
        if let Some(t) = sv_tex {
            p.image(t, inner, full_uv, Color32::WHITE);
        }
        // indicators: hue (complementary colour) on the band's middle,
        // a black ring on the square
        let c = wheel.center();
        let r_mid = d as f32 / 2.0 - 2.0 - band / 2.0;
        let a = col::angle_of_hue(hue);
        let hp = c + vec2(a.cos(), a.sin()) * r_mid;
        let comp = c32(col::hsv_to_rgb(hue + 180.0, 1.0, 1.0));
        let ind_r = (4.0 * s).round();
        p.circle_stroke(hp, ind_r, egui::Stroke::new(2.0, comp));
        let sp = pos2(
            inner.min.x + sat * (inner.width() - 1.0),
            inner.min.y + (1.0 - val) * (inner.height() - 1.0),
        );
        p.circle_stroke(sp, ind_r, egui::Stroke::new(2.0, Color32::BLACK));
        p.circle_stroke(sp, ind_r - 2.0, egui::Stroke::new(1.0, Color32::WHITE));

        // interaction
        let resp = ui.interact(wheel, Id::unique("sumi-wheel"), Sense::click_and_drag());
        if let Some(pos) = resp.interact_pointer_pos()
            && (resp.is_pointer_button_down_on() || resp.dragged())
        {
            if resp.drag_started()
                || resp.is_pointer_button_down_on() && self.color_ui.drag.is_none()
            {
                self.color_ui.drag = Some(if inner.expand(2.0).contains(pos) {
                    Drag::Square
                } else {
                    Drag::Ring
                });
            }
            match self.color_ui.drag {
                Some(Drag::Square) => {
                    let sat = ((pos.x - inner.min.x) / (inner.width() - 1.0)).clamp(0.0, 1.0);
                    let val =
                        1.0 - ((pos.y - inner.min.y) / (inner.height() - 1.0)).clamp(0.0, 1.0);
                    self.set_color_components(hue, sat, val);
                }
                Some(Drag::Ring) => {
                    let v = pos - c;
                    let h = col::hue_at_angle(v.y.atan2(v.x));
                    self.set_color_components(h, sat, val);
                }
                None => {}
            }
        } else if !ui.input(|i| i.pointer.any_down()) {
            self.color_ui.drag = None;
        }
        wheel.max.y
    }

    /// One slider row: letter, gradient bar, triangle, three-digit value.
    #[allow(clippy::too_many_arguments)]
    fn slider_row(
        &self,
        ui: &mut Ui,
        x0: f32,
        y: f32,
        w: f32,
        label: &str,
        stops: &[Color32],
        frac: f32,
        value: i32,
        id: Id,
    ) -> Option<f32> {
        let m = self.metrics;
        let s = m.scale;
        let p = ui.painter().clone();
        let bar_h = (13.0 * s).round();
        let bx = x0 + (18.0 * s).round();
        let bw = w - (18.0 * s).round() - (27.0 * s).round();
        paint::text_at(
            &p,
            x0 + (4.0 * s).round(),
            y + bar_h / 2.0,
            label,
            m.font,
            t::TEXT,
        );
        let outer = r(bx, y, bw, bar_h);
        paint::text_at(
            &p,
            outer.max.x + (5.0 * s).round(),
            y + bar_h / 2.0,
            &format!("{value:03}"),
            m.font,
            t::TEXT,
        );
        Self::gradient_bar(ui, outer, s, stops, frac, id)
    }

    pub(super) fn gradient_bar(
        ui: &mut Ui,
        outer: Rect,
        s: f32,
        stops: &[Color32],
        frac: f32,
        id: Id,
    ) -> Option<f32> {
        let p = ui.painter().clone();
        paint::sai_box(
            &p,
            outer,
            &BoxStyle {
                fill: Color32::from_gray(0xf0),
                inner: Some(t::PANEL),
                ..paint::SUNKEN
            },
        );
        let g = outer.shrink(2.0);
        gradient(&p, g, stops);
        // the hollow triangle under the bar at the value
        let tx = (g.min.x + frac.clamp(0.0, 1.0) * (g.width() - 1.0)).round();
        let th = (5.0 * s).round();
        for i in 0..th as i32 {
            let f = i as f32;
            let yy = outer.max.y + 1.0 + f;
            if i == th as i32 - 1 {
                px(&p, tx - f, yy, 2.0 * f + 1.0, 1.0, Color32::from_gray(0xba));
            } else {
                px(&p, tx - f, yy, 1.0, 1.0, Color32::from_gray(0x3d));
                px(&p, tx + f, yy, 1.0, 1.0, Color32::from_gray(0x3d));
            }
        }
        let hit = Rect::from_min_max(outer.min, pos2(outer.max.x, outer.max.y + th + 1.0));
        let resp = ui.interact(hit, id, Sense::click_and_drag());
        if (resp.is_pointer_button_down_on() || resp.dragged())
            && let Some(pos) = resp.interact_pointer_pos()
        {
            return Some(((pos.x - g.min.x) / (g.width() - 1.0)).clamp(0.0, 1.0));
        }
        None
    }

    pub(super) fn rgb_sliders(&mut self, ui: &mut Ui, x0: f32, y: f32, w: f32) -> f32 {
        let s = self.metrics.scale;
        let pitch = (24.0 * s).round();
        let c = self.color.to_f32();
        let mut y = y;
        for (i, label) in ["R", "G", "B"].into_iter().enumerate() {
            let mut lo = c;
            let mut hi = c;
            lo[i] = 0.0;
            hi[i] = 1.0;
            let stops = [c32(lo), c32(hi)];
            let v = self.color.0[i];
            if let Some(f) = self.slider_row(
                ui,
                x0,
                y,
                w,
                label,
                &stops,
                f32::from(v) / 255.0,
                v as i32,
                Id::unique(("sumi-rgb", i)),
            ) {
                let mut n = c;
                n[i] = (f * 255.0).round() / 255.0;
                self.set_rgb(n);
            }
            y += pitch;
        }
        y - pitch + (13.0 * s).round() + (6.0 * s).round()
    }

    pub(super) fn hsv_sliders(&mut self, ui: &mut Ui, x0: f32, y: f32, w: f32) -> f32 {
        let s = self.metrics.scale;
        let pitch = (24.0 * s).round();
        let mode = self.ui_cfg.hsv_mode;
        let (h, s1, v1) = self.color_components();
        let hue_stops: Vec<Color32> = (0..=6)
            .map(|k| c32(col::hsv_to_rgb(k as f32 * 60.0, 1.0, 1.0)))
            .collect();
        let mut y = y;
        if let Some(f) = self.slider_row(
            ui,
            x0,
            y,
            w,
            "H",
            &hue_stops,
            (h.round() % 360.0) / 359.0,
            h.round() as i32 % 360,
            Id::unique("sumi-hsv-h"),
        ) {
            self.set_color_components((f * 359.0).round(), s1, v1);
        }
        y += pitch;
        let stops: [Color32; 101] = std::array::from_fn(|i| c32(mode.rgb(h, i as f32 / 100.0, v1)));
        if let Some(f) = self.slider_row(
            ui,
            x0,
            y,
            w,
            "S",
            &stops,
            s1,
            (s1 * 100.0).round() as i32,
            Id::unique("sumi-hsv-s"),
        ) {
            self.set_color_components(h, (f * 100.0).round() / 100.0, v1);
        }
        y += pitch;
        let stops: [Color32; 101] = std::array::from_fn(|i| c32(mode.rgb(h, s1, i as f32 / 100.0)));
        let label = if mode == HsvMode::Hsl { "L" } else { "V" };
        if let Some(f) = self.slider_row(
            ui,
            x0,
            y,
            w,
            label,
            &stops,
            v1,
            (v1 * 100.0).round() as i32,
            Id::unique("sumi-hsv-v"),
        ) {
            self.set_color_components(h, s1, (f * 100.0).round() / 100.0);
        }
        y + (13.0 * s).round() + (6.0 * s).round()
    }

    /// Four bars between two colours each: click an end to put the current
    /// colour there, click the bar to pick from it.
    pub(super) fn mid_bars(&mut self, ui: &mut Ui, x0: f32, y: f32, w: f32) -> f32 {
        let s = self.metrics.scale;
        let p = ui.painter().clone();
        let h = (18.0 * s).round();
        let pitch = (21.0 * s).round();
        let mut y = y;
        for i in 0..4 {
            let outer = r(x0 + (3.0 * s).round(), y, w - (6.0 * s).round(), h);
            paint::sai_box(
                &p,
                outer,
                &BoxStyle {
                    fill: Color32::WHITE,
                    inner: Some(t::PANEL),
                    ..paint::SUNKEN
                },
            );
            let inner = outer.shrink(2.0);
            let e = inner.height();
            let [a, b] = self
                .ui_cfg
                .mid_bars
                .get(i)
                .copied()
                .unwrap_or([[255; 3]; 2]);
            let left = r(inner.min.x, inner.min.y, e, e);
            let right = r(inner.max.x - e, inner.min.y, e, e);
            let mid = Rect::from_min_max(
                pos2(left.max.x + 3.0, inner.min.y),
                pos2(right.min.x - 3.0, inner.max.y),
            );
            let ca = Color32::from_rgb(a[0], a[1], a[2]);
            let cb = Color32::from_rgb(b[0], b[1], b[2]);
            paint::fill(&p, left, ca);
            paint::fill(&p, right, cb);
            px(
                &p,
                left.max.x + 1.0,
                inner.min.y,
                1.0,
                e,
                Color32::from_gray(0xa7),
            );
            px(
                &p,
                right.min.x - 2.0,
                inner.min.y,
                1.0,
                e,
                Color32::from_gray(0xa7),
            );
            gradient(&p, mid, &[ca, cb]);
            for (k, rect) in [(0usize, left), (1, right)] {
                if ui
                    .interact(rect, Id::unique(("sumi-mid-end", i, k)), Sense::click())
                    .clicked()
                {
                    while self.ui_cfg.mid_bars.len() <= i {
                        self.ui_cfg.mid_bars.push([[255; 3]; 2]);
                    }
                    self.ui_cfg.mid_bars[i][k] = self.color.0;
                }
            }
            let resp = ui.interact(mid, Id::unique(("sumi-mid", i)), Sense::click_and_drag());
            if (resp.is_pointer_button_down_on() || resp.dragged())
                && let Some(pos) = resp.interact_pointer_pos()
            {
                let f = ((pos.x - mid.min.x) / mid.width()).clamp(0.0, 1.0);
                let mix =
                    |u: u8, v: u8| f32::from(u) / 255.0 * (1.0 - f) + f32::from(v) / 255.0 * f;
                self.set_rgb([mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]);
            }
            y += pitch;
        }
        y - pitch + h + (5.0 * s).round()
    }
}

/// A horizontal gradient through `stops` (evenly spaced) filling `rect`.
fn gradient(p: &egui::Painter, rect: Rect, stops: &[Color32]) {
    if stops.len() < 2 {
        return;
    }
    let mut mesh = egui::Mesh::default();
    let n = stops.len() - 1;
    for (i, c) in stops.iter().enumerate() {
        let x = rect.min.x + rect.width() * i as f32 / n as f32;
        mesh.colored_vertex(pos2(x, rect.min.y), *c);
        mesh.colored_vertex(pos2(x, rect.max.y), *c);
        if i > 0 {
            let b = (i as u32) * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b, b + 1);
        }
    }
    p.add(egui::Shape::mesh(mesh));
}
