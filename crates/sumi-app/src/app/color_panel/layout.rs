use eframe::egui::{self, Color32, ColorImage, Id, Rect, TextureOptions, Ui, pos2, vec2};

use super::{App, RoundPx};
use crate::i18n::tr;
use crate::ui::color::{self as col, c32};
use crate::ui::paint::{px, r};
use crate::ui::theme as t;
use crate::ui::widgets;

impl App {
    /// The colour panel from `top` in `x0..x0+w`; returns its bottom.
    pub fn color_panel(&mut self, ui: &mut Ui, x0: f32, top: f32, w: f32) -> f32 {
        let mut locked = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(ui.max_rect())
                .id_salt("mcp-edit-lock"),
        );
        if self.mcp_running() {
            locked.disable();
        }
        let ui = &mut locked;
        let m = self.metrics;
        let s = m.scale;
        let ctx = ui.ctx().clone();
        let p = ui.painter().clone();

        // toggle buttons
        let tex = self
            .color_ui
            .toggles
            .get_or_insert_with(|| {
                ctx.load_texture(
                    "sumi-color-toggles",
                    toggle_icons(),
                    TextureOptions::NEAREST,
                )
            })
            .id();
        let (bw, bh) = ((23.0 * s).round(), m.ctrl_h);
        let mut y = top + (3.0 * s).round();
        for i in 0..6 {
            let rect = r(x0 + (3.0 * s).round() + i as f32 * (bw + 2.0), y, bw, bh);
            let on = self.color_section(i);
            let label = [
                tr("色轮"),
                tr("RGB 滑块"),
                tr("HSV/HSL 滑块"),
                tr("中间色条"),
                tr("色板"),
                tr("调色盘"),
            ][i];
            if widgets::flat_button(ui, rect, on, Id::unique(("sumi-color-toggle", i)))
                .on_hover_text(label)
                .clicked()
            {
                self.toggle_color_section(i);
            }
            let uv = Rect::from_min_size(pos2(i as f32 / 6.0, 0.0), vec2(1.0 / 6.0, 1.0));
            let icon = Rect::from_center_size(rect.center(), vec2(17.0, 15.0)).round_px();
            p.image(tex, icon, uv, Color32::WHITE);
        }
        y += bh + (3.0 * s).round();

        let mut first = true;
        let mut sep = |p: &egui::Painter, y: &mut f32| {
            if !first {
                px(p, x0, *y, w, 1.0, t::SEPARATOR);
                *y += 1.0 + (5.0 * s).round();
            }
            first = false;
        };
        if self.ui_cfg.show_wheel {
            sep(&p, &mut y);
            y = self.wheel(ui, x0, y, w);
        }
        if self.ui_cfg.show_rgb {
            sep(&p, &mut y);
            y = self.rgb_sliders(ui, x0, y, w);
        }
        if self.ui_cfg.show_hsv {
            sep(&p, &mut y);
            y = self.hsv_sliders(ui, x0, y, w);
        }
        if self.ui_cfg.show_mid_bars {
            sep(&p, &mut y);
            y = self.mid_bars(ui, x0, y, w);
        }
        if self.ui_cfg.show_swatches {
            sep(&p, &mut y);
            let height = self.ui_cfg.swatch_height.clamp(0.0, 512.0) * s;
            y = self.swatches(ui, x0, y, w, height);
            let delta =
                widgets::splitter(ui, r(x0, y, w, 1.0), Id::unique("swatch-resize"), false, &m);
            if delta != 0.0 {
                self.ui_cfg.swatch_height =
                    ((self.color_ui.grid_height + delta) / s).clamp(24.0, 512.0);
            }
            y += 1.0 + (5.0 * s).round();
        }
        if self.ui_cfg.show_scratchpad {
            if !self.ui_cfg.show_swatches {
                sep(&p, &mut y);
            }
            y = self.scratchpad(ui, x0, y, w);
            // spec-middle: the pad and swatch areas both end in a horizontal grip.
            let delta =
                widgets::splitter(ui, r(x0, y, w, 1.0), Id::unique("pad-resize"), false, &m);
            if delta != 0.0 {
                self.ui_cfg.scratchpad_height =
                    (self.ui_cfg.scratchpad_height + delta / s).clamp(24.0, 512.0);
            }
            y += 1.0 + (5.0 * s).round();
        }
        y
    }

    fn color_section(&self, i: usize) -> bool {
        let c = &self.ui_cfg;
        [
            c.show_wheel,
            c.show_rgb,
            c.show_hsv,
            c.show_mid_bars,
            c.show_swatches,
            c.show_scratchpad,
        ][i]
    }

    fn toggle_color_section(&mut self, i: usize) {
        let c = &mut self.ui_cfg;
        let f = match i {
            0 => &mut c.show_wheel,
            1 => &mut c.show_rgb,
            2 => &mut c.show_hsv,
            3 => &mut c.show_mid_bars,
            4 => &mut c.show_swatches,
            _ => &mut c.show_scratchpad,
        };
        *f = !*f;
    }
}

/// The six toggle icons (17×15 each), drawn in code.
fn toggle_icons() -> ColorImage {
    let (w, h) = (17usize, 15usize);
    let mut img = ColorImage::filled([w * 6, h], Color32::TRANSPARENT);
    let mut set = |i: usize, x: usize, y: usize, c: Color32| {
        if x < w && y < h {
            img[(i * w + x, y)] = c;
        }
    };
    // 1: a small hue ring
    for y in 0..15 {
        for x in 0..15 {
            let (dx, dy) = (x as f32 - 7.0, y as f32 - 7.0);
            let d = (dx * dx + dy * dy).sqrt();
            if (5.0..=7.4).contains(&d) {
                set(
                    0,
                    x + 1,
                    y,
                    c32(col::hsv_to_rgb(col::hue_at_angle(dy.atan2(dx)), 1.0, 1.0)),
                );
            }
        }
    }
    // 2, 3: three bars; 3 has a hue-like top bar
    for (i, bars) in [(1usize, 0u8), (2, 1)] {
        for b in 0..3 {
            for x in 0..15 {
                let g = if bars == 1 && b == 0 {
                    [40u8, 90, 60, 120, 70, 100, 50][x * 7 / 15]
                } else {
                    (x as u8) * 6
                };
                for k in 0..3 {
                    set(i, x + 1, 2 + b * 4 + k, Color32::from_gray(g));
                }
            }
        }
    }
    // 4: mid-colour bars
    for b in 0..4 {
        for x in 0..17 {
            let g = if x < 3 {
                40
            } else if x > 13 {
                200
            } else {
                40 + (x as u8 - 3) * 16
            };
            for k in 0..2 {
                set(3, x, 2 + b * 3 + k, Color32::from_gray(g));
            }
        }
    }
    // 5: swatches 6×4
    for cy in 0..4 {
        for cx in 0..6 {
            let g = [60u8, 120, 180, 90, 150, 210][(cx + cy) % 6];
            for k in 0..4 {
                set(4, cx * 3 + k % 2, 3 + cy * 3 + k / 2, Color32::from_gray(g));
            }
        }
    }
    // 6: a framed pad with a smudge
    for x in 0..17 {
        set(5, x, 1, Color32::from_gray(0xae));
        set(5, x, 13, Color32::from_gray(0xae));
    }
    for y in 1..14 {
        set(5, 0, y, Color32::from_gray(0xae));
        set(5, 16, y, Color32::from_gray(0xae));
        for x in 1..16 {
            let (dx, dy) = (x as f32 - 8.0, (y as f32 - 7.0) * 1.6);
            let d = (dx * dx + dy * dy).sqrt();
            let g = if d < 5.0 {
                (60.0 + d * 25.0) as u8
            } else {
                255
            };
            set(5, x, y, Color32::from_gray(g));
        }
    }
    img
}
