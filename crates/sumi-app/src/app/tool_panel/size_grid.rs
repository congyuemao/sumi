//! Brush-size multipliers and size-grid drawing.
//! Compact numeric cells adapted from GrazySAI's main.rs::size_grid
//! (MIT, 0dece6ff075471c662c1aaf62d67ff750df37fc9; see THIRD-PARTY-NOTICES.md).

use super::SIZES;
use crate::app::App;
use crate::ui::paint::{self, BoxStyle, px, r};
use crate::ui::theme as t;
use crate::ui::widgets;
use eframe::egui::{Color32, Id, Rect, Sense, Ui, pos2};

/// 大小倍率 choices.
pub(super) const MULTS: [f32; 7] = [0.1, 0.5, 1.0, 5.0, 10.0, 20.0, 50.0];

impl App {
    pub(crate) fn size_cell_height(&self) -> f32 {
        // SAI switches list presentation. Its compact row height is unconfirmed;
        // sumi uses GrazySAI's 24 px numeric rows and the measured 35 px dot rows.
        let height = if self.ui_cfg.size_numbers_only {
            24.0
        } else {
            35.0
        };
        (height * self.metrics.scale).round()
    }

    pub(crate) fn min_size_grid_height(&self) -> f32 {
        let rows = if self.ui_cfg.size_numbers_only {
            4.0
        } else {
            3.0
        };
        rows * self.size_cell_height() + 4.0
    }

    /// The size list's height above the brush settings: as dragged with
    /// its splitter, at least one row, by default
    /// [`Self::min_size_grid_height`].
    pub(crate) fn top_size_list_height(&self) -> f32 {
        let s = self.metrics.scale;
        let h = self.ui_cfg.size_list_height;
        if !h.is_finite() || h <= 0.0 {
            return self.min_size_grid_height();
        }
        let one_row = self.size_cell_height() + 4.0;
        (h * s).round().clamp(one_row, (600.0 * s).round())
    }

    pub(super) fn size_grid(&mut self, ui: &mut Ui, grid: Rect) {
        let m = self.metrics;
        let s = m.scale;
        let p = ui.painter().clone();
        paint::sai_box(
            &p,
            grid,
            &BoxStyle {
                fill: t::PANEL,
                ..paint::SUNKEN
            },
        );
        let sb = r(
            grid.max.x - 2.0 - m.scroll_w,
            grid.min.y + 2.0,
            m.scroll_w,
            grid.height() - 4.0,
        );
        let area = Rect::from_min_max(
            pos2(grid.min.x + 2.0, grid.min.y + 2.0),
            pos2(sb.min.x - 1.0, grid.max.y - 2.0),
        );
        let (cw, ch) = ((36.0 * s).round(), self.size_cell_height());
        let rows = SIZES.len().div_ceil(5) as f32;
        let total = rows * ch + 1.0;
        self.tool_ui.size_scroll = self
            .tool_ui
            .size_scroll
            .clamp(0.0, (total - area.height()).max(0.0));
        if let Some(v) = widgets::scroll_bar(
            ui,
            sb,
            Id::unique("sumi-size-scroll"),
            true,
            total,
            area.height(),
            self.tool_ui.size_scroll,
        ) {
            self.tool_ui.size_scroll = v;
        }
        if ui
            .ctx()
            .pointer_hover_pos()
            .is_some_and(|q| area.contains(q))
        {
            let d = ui.input(|i| i.smooth_scroll_delta.y);
            self.tool_ui.size_scroll =
                (self.tool_ui.size_scroll - d).clamp(0.0, (total - area.height()).max(0.0));
        }
        let clip = p.with_clip_rect(area);
        paint::fill(&clip, area, Color32::from_gray(0xe0));
        let size = self.brush().size;
        let soft = self.brush().hardness < 0.5;
        let current = SIZES.iter().position(|v| (v - size).abs() < 1e-3);
        for (i, v) in SIZES.iter().enumerate() {
            let x = area.min.x + 1.0 + (i % 5) as f32 * cw;
            let y = area.min.y + 1.0 + (i / 5) as f32 * ch - self.tool_ui.size_scroll;
            let rect = r(x, y, cw - 1.0, ch - 1.0);
            if rect.max.y < area.min.y || rect.min.y > area.max.y {
                continue;
            }
            if current == Some(i) {
                paint::fill(&clip, rect, t::SEL_EDGE);
                paint::fill(&clip, rect.shrink(1.0), t::SEL_INNER);
                paint::fill(&clip, rect.shrink(2.0), t::SEL_FILL);
            } else {
                paint::fill(&clip, rect, Color32::WHITE);
            }
            let label_y = if self.ui_cfg.size_numbers_only {
                rect.center().y
            } else {
                let d = dot_diameter(*v) * s;
                let c = pos2(
                    rect.min.x + (17.5 * s).round(),
                    rect.min.y + (12.5 * s).round(),
                );
                if soft {
                    for k in 0..4 {
                        let f = 1.0 - k as f32 * 0.25;
                        clip.circle_filled(
                            c,
                            d / 2.0 * f,
                            Color32::from_black_alpha((70.0 + 60.0 * k as f32) as u8),
                        );
                    }
                } else if d <= 1.0 {
                    px(&clip, c.x.floor(), c.y.floor(), 1.0, 1.0, Color32::BLACK);
                } else {
                    clip.circle_filled(c, d / 2.0, Color32::BLACK);
                }
                rect.min.y + (27.0 * s).round()
            };
            let label = if *v < 10.0 && v.fract() != 0.0 {
                format!("{v:.1}")
            } else {
                format!("{v:.0}")
            };
            let lw = paint::text_width(ui.ctx(), &label, m.font_small);
            paint::text_at(
                &clip,
                rect.center().x - lw / 2.0,
                label_y,
                &label,
                m.font_small,
                t::TEXT,
            );
            let vis = rect.intersect(area);
            if vis.is_positive()
                && ui
                    .interact(vis, Id::unique(("sumi-size-cell", i)), Sense::click())
                    .clicked()
            {
                let size = v.min(self.brush_size_limit());
                self.brush_mut().size = size;
                // The slider above goes by the settings shown. On a pen layer
                // and for the selection pens those are not the current
                // raster brush's.
                let shown = self.brush().tool;
                let mult = self.tool_ui.mult.get(&shown).copied().unwrap_or(1.0);
                if let Some(fit) = wider_range(size, mult) {
                    self.tool_ui.mult.insert(shown, fit);
                }
            }
        }
    }
}

/// The size slider's multiplier when `size` is beyond its range (0 to 100
/// times `mult`).
fn wider_range(size: f32, mult: f32) -> Option<f32> {
    (size > 100.0 * mult).then(|| {
        MULTS
            .into_iter()
            .find(|m| size <= 100.0 * m)
            .unwrap_or(MULTS[MULTS.len() - 1])
    })
}

#[test]
fn a_size_beyond_the_slider_widens_its_range() {
    assert_eq!(wider_range(300.0, 0.1), Some(5.0));
    assert_eq!(wider_range(1000.0, 1.0), Some(10.0));
    assert_eq!(wider_range(100.0, 1.0), None);
}

/// SAI's dot sizes in the size grid.
fn dot_diameter(v: f32) -> f32 {
    if v <= 1.5 {
        1.0
    } else if v >= 20.0 {
        19.0
    } else {
        let d = v.round() as i32;
        (if d % 2 == 0 { d + 1 } else { d }) as f32
    }
}
