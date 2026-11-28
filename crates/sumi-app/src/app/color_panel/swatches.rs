use eframe::egui::{self, Color32, Id, Rect, Sense, Ui, pos2, vec2};
use sumi_core::Color;

use super::{App, HISTORY, SwatchDrag};
use crate::i18n::tr;
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::{self, BoxStyle, px, r};
use crate::ui::theme as t;
use crate::ui::widgets;

impl App {
    /// Remember a colour that was painted with (the swatches' top row).
    pub fn note_color_used(&mut self) {
        if self.transparent_paint {
            return;
        }
        let c = self.color.0;
        let h = &mut self.ui_cfg.color_history;
        if h.first() == Some(&c) {
            return;
        }
        h.retain(|x| *x != c);
        h.insert(0, c);
        h.truncate(HISTORY);
    }

    pub(super) fn swatches(&mut self, ui: &mut Ui, x0: f32, y: f32, w: f32, height: f32) -> f32 {
        self.ui_cfg.ensure_swatch_sets();
        let m = self.metrics;
        let s = m.scale;
        let p = ui.painter().clone();
        let usable = (w - m.scroll_w - 4.0).max(1.0);
        let history_step = (15.0 * s).round().min(usable / HISTORY as f32);
        let history = r(
            x0,
            y,
            history_step * HISTORY as f32 + 3.0,
            history_step + 3.0,
        );
        let style = BoxStyle {
            fill: t::PANEL,
            ..paint::SUNKEN
        };
        paint::sai_box(&p, history, &style);
        for i in 0..HISTORY {
            let cell = r(
                x0 + 2.0 + i as f32 * history_step,
                y + 2.0,
                history_step - 1.0,
                history_step - 1.0,
            );
            if let Some(rgb) = self.ui_cfg.color_history.get(i).copied() {
                paint::fill(&p, cell, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                if ui
                    .interact(cell, Id::unique(("sumi-hist", i)), Sense::click())
                    .clicked()
                {
                    self.color = Color(rgb);
                    self.transparent_paint = false;
                }
            } else {
                checker(&p, cell);
            }
        }
        // Clicking the button beside the twelve history cells, as in SAI 2,
        // opens the swatch picker.
        let arrow = r(
            history.right(),
            y,
            (w - history.width()).min(m.ctrl_h),
            history.height(),
        );
        let selector = ui.interact(arrow, Id::unique("swatch.selector"), Sense::click());
        let inset = (6.0 * s).min(arrow.width() * 0.5);
        paint::tri_down(
            &p,
            pos2(arrow.right() - inset, arrow.center().y),
            (6.0 * s).round(),
            t::TEXT,
        );
        let active = self.ui_cfg.active_swatch_set;
        egui::Popup::menu(&selector).show(|ui| {
            let item = |ui: &mut Ui, id: Id, label: &str, selected: bool| {
                let (_, rect) = ui.allocate_space(vec2(156.0 * s, m.ctrl_h));
                let response = widgets::flat_button(ui, rect, selected, id);
                paint::text_at(
                    &ui.painter_at(rect),
                    rect.left() + 4.0 * s,
                    rect.center().y,
                    label,
                    m.font,
                    t::TEXT,
                );
                response.clicked()
            };
            let mut choice = None;
            egui::ScrollArea::vertical()
                .max_height(12.0 * m.ctrl_h)
                .show(ui, |ui| {
                    for (index, set) in self.ui_cfg.swatch_sets.iter().enumerate() {
                        let label = set
                            .group
                            .checked_sub(1)
                            .and_then(|group| self.ui_cfg.swatch_groups.get(group))
                            .map(|group| format!("{group} / {}", set.name));
                        if item(
                            ui,
                            Id::unique(format!("swatch.set.{index}")),
                            label.as_deref().unwrap_or(&set.name),
                            index == active,
                        ) {
                            choice = Some(index);
                        }
                    }
                });
            ui.separator();
            if let Some(index) = choice {
                self.ui_cfg.select_swatch_set(index);
            } else if item(ui, Id::unique("swatch.create"), tr("新建色板…"), false) {
                self.open_swatch_manager(true);
            } else if item(ui, Id::unique("swatch.manage"), tr("管理色板…"), false) {
                self.open_swatch_manager(false);
            } else {
                return;
            }
            ui.close();
        });
        let grid_y = history.bottom() + (4.0 * s).round();
        let active = self.ui_cfg.active_swatch_set;
        let set = &mut self.ui_cfg.swatch_sets[active];
        let (cols, rows) = set.size.grid();
        // SAI 2 fixes the column count for each swatch size. The large grid pitch is
        // 22 px at 150%. Sumi fits the pitches to the available panel width.
        let step = (usable / cols as f32).min(180.0 * s / cols as f32).max(2.0);
        let height = if height > 0.0 {
            height.max(step + 4.0)
        } else {
            rows as f32 * step + 4.0
        };
        let grid = r(x0, grid_y, w, height);
        self.color_ui.grid_height = height;
        paint::sai_box(&p, grid, &style);
        let total = set.slot_count();
        let total_height = total.div_ceil(cols) as f32 * step;
        let page = height - 4.0;
        let max_offset = (total_height - page).max(0.0);
        let scroll_id = Id::unique(("sumi-swatch-scroll", active));
        let mut offset: f32 = ui.ctx().data(|d| d.get_temp(scroll_id)).unwrap_or(0.0);
        if max_offset > 0.0 && ui.rect_contains_pointer(grid) {
            offset -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        offset = offset.clamp(0.0, max_offset);
        let bar = r(
            grid.right() - 2.0 - m.scroll_w,
            grid.top() + 2.0,
            m.scroll_w,
            page,
        );
        if let Some(v) = widgets::scroll_bar(
            ui,
            bar,
            scroll_id.with("bar"),
            true,
            total_height,
            page,
            offset,
        ) {
            offset = v.clamp(0.0, max_offset);
        }
        ui.ctx().data_mut(|d| d.insert_temp(scroll_id, offset));
        let clip = Rect::from_min_max(
            grid.min + vec2(2.0, 2.0),
            pos2(bar.left(), grid.bottom() - 2.0),
        );
        let painter = p.with_clip_rect(clip.intersect(ui.clip_rect()));
        let first = (offset / step).floor() as usize * cols;
        let end = (((offset + page) / step).ceil() as usize * cols).min(total);
        for k in first..end {
            let cell = r(
                clip.left() + (k % cols) as f32 * step,
                clip.top() + (k / cols) as f32 * step - offset,
                step - 1.0,
                step - 1.0,
            );
            let resp = ui.interact(
                cell.intersect(clip),
                Id::unique(format!("swatch.{k}")),
                Sense::click_and_drag(),
            );
            let color = set.cells.get(k).copied().flatten();
            match color {
                Some(rgb) => {
                    paint::fill(&painter, cell, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                    if resp.clicked() {
                        self.color = Color(rgb);
                        self.transparent_paint = false;
                    }
                    resp.dnd_set_drag_payload(SwatchDrag {
                        set: active,
                        cell: k,
                    });
                }
                None => {
                    checker(&painter, cell);
                    if resp.clicked() {
                        set.store(k, self.color.0);
                    }
                }
            }
            if let Some(src) = resp.dnd_release_payload::<SwatchDrag>()
                && src.set == active
            {
                set.move_cell(src.cell, k);
            }
            if let Some(name) = set.names.get(&k) {
                resp.clone().on_hover_text(name.as_str());
            }
            // Store, delete and name act on the swatch slot that was right-clicked, as in SAI 2.
            resp.context_menu(|ui| {
                let mut item = |id, label, enabled| {
                    let (_, rect) = ui.allocate_space(vec2(112.0 * s, m.ctrl_h));
                    dlg::text_button(ui, rect, label, enabled, Id::unique(id), &m)
                };
                if item("swatch.store", tr("存入前景色"), true) {
                    set.store(k, self.color.0);
                } else if item("swatch.rename", tr("颜色名称…"), color.is_some()) {
                    self.color_ui.rename_swatch =
                        Some((active, k, set.names.get(&k).cloned().unwrap_or_default()));
                } else if item("swatch.delete", tr("删除颜色"), color.is_some()) {
                    if let Some(rgb) = color {
                        self.color = Color(rgb);
                        self.transparent_paint = false;
                    }
                    set.clear(k);
                } else {
                    return;
                }
                ui.close();
            });
        }
        if let Some((index, slot, name)) = self.color_ui.rename_swatch.as_mut() {
            let edit = Id::unique("swatch.name");
            let result = dlg::show(
                ui.ctx(),
                "swatch-name",
                tr("颜色名称"),
                vec2(272.0, 100.0),
                true,
                &m,
                |ui, content| {
                    let field = r(
                        content.left() + 8.0 * s,
                        content.top() + 6.0 * s,
                        content.width() - 16.0 * s,
                        m.ctrl_h,
                    );
                    dlg::text_box(ui, field, edit, name, false, &m);
                    dlg::focus_once(ui, edit, name.chars().count());
                    dlg::ok_cancel(ui, content, &m)
                },
            );
            if result.is_some() {
                if matches!(result, Some(Answer::Ok))
                    && let Some(set) = self.ui_cfg.swatch_sets.get_mut(*index)
                {
                    set.rename_cell(*slot, name);
                }
                dlg::reset_focus(ui.ctx(), &[edit]);
                self.color_ui.rename_swatch = None;
            }
        }
        grid.bottom() + (5.0 * s).round()
    }
}

/// An empty swatch: a 2×2 checkerboard.
fn checker(p: &egui::Painter, c: Rect) {
    let hw = (c.width() / 2.0).floor();
    let hh = (c.height() / 2.0).floor();
    let (a, b) = (Color32::from_gray(0xe0), Color32::from_gray(0xf0));
    px(p, c.min.x, c.min.y, hw, hh, a);
    px(p, c.min.x + hw, c.min.y, c.width() - hw, hh, b);
    px(p, c.min.x, c.min.y + hh, hw, c.height() - hh, b);
    px(
        p,
        c.min.x + hw,
        c.min.y + hh,
        c.width() - hw,
        c.height() - hh,
        a,
    );
}
