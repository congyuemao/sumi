//! Brush settings, including shape and texture rows.
//! Size-list placement adapted from GrazySAI's main.rs (MIT,
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9; see THIRD-PARTY-NOTICES.md).
//! Pixel Art picker row adapted from GrazySAI paint-app/src/main.rs,
//! commit 0dece6f (MIT); see THIRD-PARTY-NOTICES.md.

use super::detail_rows::DetailRows;
use super::helpers::{hardness_icon, pressure_toggle};
use super::size_grid::MULTS;
use crate::app::App;
use crate::app::ToolQuestion;
use crate::app::assets::AssetPicker;
use crate::i18n::{tr, trf};
use crate::ui::icons::{Icon, Icons};
use crate::ui::paint::{self, px, r};
use crate::ui::theme as t;
use crate::ui::widgets::{self, DropItem};
use eframe::egui::{self, Color32, Id, Rect, Sense, Ui, pos2};
use sumi_core::brush::{BrushShape, BrushTexture, HARDNESS_STEPS, ShapeKind};
use sumi_core::texture::Kind;
use sumi_core::{BrushParams, ToolKind};

impl super::ToolPanel {
    /// Saved snapshots come from this map, with one entry per tool. Their
    /// stable file order is irrelevant when comparing against the live map.
    pub(in crate::app) fn matches_size_mults(&self, saved: &[(ToolKind, f32)]) -> bool {
        self.mult.len() == saved.len()
            && saved
                .iter()
                .all(|(kind, value)| self.mult.get(kind) == Some(value))
    }
}

#[test]
fn saved_brush_multipliers_match_in_either_order_and_detect_edits() {
    let mut panel = super::ToolPanel::default();
    let entries = [(ToolKind::Brush, 2.), (ToolKind::Pencil, 1.)];
    panel.mult.extend(entries);
    assert!(panel.matches_size_mults(&entries));
    assert!(panel.matches_size_mults(&[entries[1], entries[0]]));
    assert!(!panel.matches_size_mults(&entries[..1]));
    panel.mult.insert(ToolKind::Pencil, 3.);
    assert!(!panel.matches_size_mults(&entries));
    panel.mult.remove(&ToolKind::Brush);
    assert!(!panel.matches_size_mults(&entries));
}

struct BrushLayout<'a> {
    p: &'a egui::Painter,
    m: t::Metrics,
    s: f32,
    x0: f32,
    w: f32,
    ch: f32,
    tool: ToolKind,
}

struct SliderColumns {
    lx: f32,
    col: f32,
    ctl_x: f32,
    bar_x: f32,
    bar_w: f32,
    short_w: f32,
    bh: f32,
}

impl App {
    /// Preview, blend mode and hardness, parameters, and the size grid.
    pub(super) fn brush_area(
        &mut self,
        ui: &mut Ui,
        icons: &Icons,
        x0: f32,
        y: f32,
        w: f32,
        bottom: f32,
    ) -> f32 {
        let m = self.metrics;
        let s = m.scale;
        let p = ui.painter().clone();
        if self.pen_active() && self.path_tool() == crate::app::pen::PenTool::Edit {
            return self.pen_edit_modes(ui, x0, y, s, m);
        }
        // the kind of the settings shown (the selection pen's are a pencil's)
        let tool = self.brush().tool;
        let mut y = y;
        let min_grid = self.min_size_grid_height();
        if self.ui_cfg.size_list_on_top {
            // With this preference, the brush size list appears above the
            // settings with a splitter under it.
            let list_h = self.top_size_list_height();
            self.size_grid(ui, r(x0, y, w, list_h));
            y += list_h + (3.0 * s).round();
            let delta = widgets::splitter(
                ui,
                r(x0, y, w, 1.0),
                Id::unique("sumi-size-list-resize"),
                false,
                &m,
            );
            if delta != 0.0 {
                // top_size_list_height keeps it at one row or more
                self.ui_cfg.size_list_height = ((list_h + delta) / s).max(1.0);
            }
            y += (4.0 * s).round();
        }
        if self.ui_cfg.show_brush_preview {
            let pr = r(x0, y, w, (55.0 * s).round());
            self.brush_preview(&p, pr);
            y = pr.max.y + (3.0 * s).round();
        }
        // drawing mode: the 特效笔's blend mode (other brushes paint 正常)
        // and hardness
        let ch = m.combo_h;
        let layout = BrushLayout {
            p: &p,
            m,
            s,
            x0,
            w,
            ch,
            tool,
        };
        y = self.blend_and_hardness_row(ui, &layout, y);

        let columns = layout.slider_columns(ui);
        let (mut y, mut b) = self.size_rows(ui, icons, &layout, &columns, y);
        y = layout.density_rows(ui, icons, &columns, y, &mut b);

        if self.pen_active() {
            // a pen layer: 矢量化 instead of shape, texture and mixing
            y = self.vectorize_rows(ui, x0, y, w, &mut b);
        } else {
            y = self.shape_texture_rows(ui, &layout, &columns, y, &mut b);
            y = layout.effect_rows(ui, y, &mut b);
            y = self.mixing_rows(ui, icons, &layout, &columns, y, &mut b);
        }
        if b != *self.brush() {
            *self.brush_mut() = b;
        }

        if self.ui_cfg.size_list_on_top {
            return y;
        }
        // The lower list fills the space above the three buttons.
        let btn_h = (19.0 * s).round();
        let grid_bottom = (bottom - btn_h - (3.0 * s).round()).max(y + min_grid);
        let grid = Rect::from_min_max(pos2(x0, y), pos2(x0 + w, grid_bottom));
        self.size_grid(ui, grid);
        grid.max.y
    }

    fn pen_edit_modes(&mut self, ui: &mut Ui, x0: f32, y: f32, s: f32, m: t::Metrics) -> f32 {
        use crate::app::pen::PathEditMode;
        let mut row = y;
        for (idx, (mode, label)) in PathEditMode::OPTIONS.into_iter().enumerate() {
            let (clicked, _) = crate::ui::dialog::radio(
                ui,
                pos2(x0 + (6.0 * s).round(), row),
                label,
                self.pen.edit_mode == mode,
                true,
                Id::unique(("pen-edit-mode", idx)),
                &m,
            );
            if clicked {
                self.pen.edit_mode = mode;
            }
            row += (20.0 * s).round();
        }
        row
    }

    fn blend_and_hardness_row(&mut self, ui: &mut Ui, layout: &BrushLayout<'_>, mut y: f32) -> f32 {
        let BrushLayout {
            p,
            m,
            s,
            x0,
            w,
            ch,
            tool,
        } = *layout;
        let effect = tool == ToolKind::EffectPen;
        let modes: Vec<DropItem> = sumi_core::BlendMode::MENU
            .iter()
            .map(|&mode| DropItem::Text(crate::panels::blend_name(mode).into()))
            .collect();
        let current = self.brush().blend;
        let label = if effect {
            crate::panels::blend_name(current)
        } else {
            tr("正常")
        };
        if let Some(k) = widgets::combo(
            ui,
            r(x0 + (3.0 * s).round(), y, (98.0 * s).round(), ch),
            Id::unique("sumi-brush-blend"),
            label,
            &modes,
            sumi_core::BlendMode::MENU
                .iter()
                .position(|&mode| mode == current),
            effect,
            &m,
        ) {
            self.brush_mut().blend = sumi_core::BlendMode::MENU[k];
        }
        let hg = r(
            x0 + (105.0 * s).round(),
            y,
            w - (105.0 * s).round() - (3.0 * s).round(),
            ch,
        );
        if tool == ToolKind::Scatter {
            let b = self.brush();
            let name = b.scatter.as_ref().map_or("", |sc| sc.shape.as_str());
            let loaded = !name.is_empty() && {
                let key = Id::unique(("scatter-picture-loaded", self.assets.generation, name));
                ui.ctx().data_mut(|data| {
                    *data.get_temp_mut_or_insert_with(key, || {
                        sumi_core::texture::texture(Kind::Scatter, name).is_some()
                    })
                })
            };
            let h = b.details.scatter_hardness.unwrap_or(100);
            if let Some(value) = widgets::value_bar(
                ui,
                hg,
                Id::unique("scatter-hardness"),
                f32::from(h) / 100.0,
                &trf("硬度 {h}%", &[("h", &h)]),
                !loaded,
                &m,
            ) {
                self.brush_mut().details.scatter_hardness = Some((value * 100.0).round() as u8);
            }
        } else {
            paint::sai_box(p, hg, &paint::SUNKEN);
            let (hw, hh) = ((17.0 * s).round(), (15.0 * s).round());
            for (i, &h) in HARDNESS_STEPS.iter().enumerate() {
                let rect = r(
                    hg.min.x + 2.0 + i as f32 * (hw + 1.0),
                    hg.min.y + 2.0,
                    hw,
                    hh,
                );
                let on = (self.brush().hardness - h).abs() < 1e-4;
                if on {
                    paint::fill(p, rect, t::SEL_EDGE);
                    paint::fill(p, rect.shrink(1.0), t::SEL_INNER);
                    paint::fill(p, rect.shrink(2.0), t::SEL_FILL);
                }
                hardness_icon(p, rect, i);
                if ui
                    .interact(rect, Id::unique(("sumi-hard", i)), Sense::click())
                    .clicked()
                {
                    self.brush_mut().hardness = h;
                }
            }
        }
        y += ch + (6.0 * s).round();
        y
    }

    fn size_rows(
        &mut self,
        ui: &mut Ui,
        icons: &Icons,
        layout: &BrushLayout<'_>,
        columns: &SliderColumns,
        mut y: f32,
    ) -> (f32, BrushParams) {
        let BrushLayout { p, m, s, tool, .. } = *layout;
        let SliderColumns {
            ctl_x,
            bar_x,
            bar_w,
            short_w,
            bh,
            ..
        } = *columns;
        // 画笔大小 with its multiplier
        let default_mult = if self.brush_size_of(tool) <= 10.0 {
            0.1
        } else {
            1.0
        };
        let mult = *self.tool_ui.mult.entry(tool).or_insert(default_mult);
        columns.row(layout, tr("画笔大小"), y);
        let tri = r(ctl_x, y, bh, bh);
        paint::tri_down(p, tri.center(), 9.0, Color32::from_gray(0x37));
        let mid = format!("x{mult:.1}");
        let range = 100.0 * mult;
        let size = self.brush().size;
        if let Some(f) = widgets::value_bar(
            ui,
            r(bar_x, y, bar_w, bh),
            Id::unique("sumi-size"),
            size / range,
            &format!("{size:.1}"),
            true,
            &m,
        ) {
            self.brush_mut().size = (f * range).clamp(0.1, self.brush_size_limit()).max(mult);
        }
        paint::text_at(p, bar_x + 4.0, y + bh / 2.0, &mid, m.font, t::TEXT);
        let id = Id::unique("sumi-mult");
        let open_id = id.with("open");
        let open = ui.ctx().data(|d| d.get_temp(open_id)).unwrap_or(false);
        if ui.interact(tri, id, Sense::click()).clicked() {
            ui.ctx().data_mut(|d| d.insert_temp(open_id, !open));
        }
        if open {
            let items: Vec<_> = MULTS
                .iter()
                .map(|v| DropItem::Text(format!("×{v:.1}")))
                .collect();
            let selected = MULTS.iter().position(|v| (*v - mult).abs() < 1e-4);
            if let Some(i) = widgets::drop_list(
                ui.ctx(),
                id,
                r(ctl_x, y, 74.0 * s, bh),
                &items,
                selected,
                &m,
            ) {
                self.tool_ui.mult.insert(tool, MULTS[i]);
                ui.ctx().data_mut(|d| d.insert_temp(open_id, false));
            }
        }
        y += (18.0 * s).round();

        // 最小大小 (pressure toggle)
        columns.row(layout, tr("最小大小"), y);
        let mut b = self.brush().clone();
        if pressure_toggle(
            ui,
            icons,
            r(ctl_x, y, bh, bh),
            b.size_by_pressure,
            Id::unique("sumi-p-size"),
        ) {
            b.size_by_pressure = !b.size_by_pressure;
        }
        let txt = format!("{:.0}%", b.min_size * 100.0);
        if let Some(f) = widgets::value_bar(
            ui,
            r(bar_x, y, short_w, bh),
            Id::unique("sumi-min-size"),
            b.min_size,
            &txt,
            b.size_by_pressure,
            &m,
        ) {
            b.min_size = (f * 100.0).round() / 100.0;
        }
        y += (21.0 * s).round();
        (y, b)
    }

    fn shape_texture_rows(
        &mut self,
        ui: &mut Ui,
        layout: &BrushLayout<'_>,
        columns: &SliderColumns,
        mut y: f32,
        b: &mut BrushParams,
    ) -> f32 {
        let BrushLayout {
            p, m, s, x0, w, ch, ..
        } = *layout;
        let shape_label = b.shape.as_ref().map_or_else(
            || tr("【常规的圆形】").to_string(),
            |sh| match sh.kind {
                ShapeKind::Bristle => trf(
                    "鬃毛：{name}",
                    &[("name", &crate::app::assets::asset_label(&sh.name))],
                ),
                ShapeKind::Blot => crate::app::assets::asset_label(&sh.name).to_owned(),
            },
        );
        let shape_label = if b.details.image_shape {
            trf(
                "形状：{name}",
                &[(
                    "name",
                    &b.scatter
                        .as_ref()
                        .map_or("", |sc| crate::app::assets::asset_label(sc.shape.as_str())),
                )],
            )
        } else {
            shape_label
        };
        let tex_label = match &b.texture {
            None => tr("【无纹理】").to_string(),
            Some(tx) => tx
                .name
                .as_deref()
                .map_or(tr("【图层纸张】"), crate::app::assets::asset_label)
                .to_owned(),
        };
        y = layout.pixel_picker_row(ui, columns, y, b);
        let scatter_tool = b.tool == ToolKind::Scatter;
        let scatter_name = b
            .scatter
            .as_ref()
            .map(|sc| sc.shape.clone())
            .unwrap_or_default();
        for (row_i, open) in self
            .tool_ui
            .grain_open
            .into_iter()
            .enumerate()
            .take(if b.tool.binary() { 0 } else { 2 })
        {
            px(p, x0, y, w, 1.0, t::SEPARATOR);
            y += (4.0 * s).round();
            let tri = r(x0, y, (11.0 * s).round(), ch);
            if ui
                .interact(
                    tri,
                    Id::unique(if row_i == 0 {
                        "sumi-shape-open"
                    } else {
                        "sumi-texture-open"
                    }),
                    Sense::click(),
                )
                .clicked()
            {
                self.tool_ui.grain_open[row_i] = !open;
            }
            let brown = Color32::from_rgb(0x80, 0x40, 0x20);
            if open {
                paint::tri_down(p, pos2(x0 + 5.0, y + ch / 2.0), 9.0, brown);
            } else {
                paint::tri_right(p, pos2(x0 + 4.0, y + ch / 2.0), 9.0, brown);
            }
            let scatter_label = if scatter_name.is_empty() {
                tr("【常规的圆形】").to_owned()
            } else {
                trf(
                    "散布：{name}",
                    &[("name", &crate::app::assets::asset_label(&scatter_name))],
                )
            };
            let label = if row_i == 0 && scatter_tool {
                &scatter_label
            } else if row_i == 0 {
                &shape_label
            } else {
                &tex_label
            };
            let picked = widgets::combo_lazy(
                ui,
                r(x0 + (12.0 * s).round(), y, (118.0 * s).round(), ch),
                Id::unique(("sumi-shape", row_i)),
                label,
                || {
                    if row_i == 0 && scatter_tool {
                        let scatter = self
                            .assets
                            .picker(&[tr("【常规的圆形】")], &[(Kind::Scatter, "")]);
                        let sel = scatter.index(Kind::Scatter, &scatter_name).unwrap_or(0);
                        (scatter, Some(sel))
                    } else if row_i == 0 {
                        let shapes = self.assets.picker(
                            &[tr("【常规的圆形】")],
                            &[
                                (Kind::Blot, ""),
                                (Kind::Bristle, tr("鬃毛：")),
                                (Kind::BrushShape, tr("形状：")),
                            ],
                        );
                        let sel = if b.details.image_shape {
                            b.scatter
                                .as_ref()
                                .and_then(|s| shapes.index(Kind::BrushShape, &s.shape))
                        } else {
                            b.shape.as_ref().and_then(|s| {
                                let kind = match s.kind {
                                    ShapeKind::Blot => Kind::Blot,
                                    ShapeKind::Bristle => Kind::Bristle,
                                };
                                shapes.index(kind, &s.name)
                            })
                        };
                        (shapes, Some(sel.unwrap_or(0)))
                    } else {
                        let textures = self.assets.picker(
                            &[tr("【无纹理】"), tr("【图层纸张】")],
                            &[(Kind::BrushTexture, "")],
                        );
                        let sel = match &b.texture {
                            None => 0,
                            Some(tx) => tx
                                .name
                                .as_deref()
                                .map_or(1, |n| textures.index(Kind::BrushTexture, n).unwrap_or(0)),
                        };
                        (textures, Some(sel))
                    }
                },
                true,
                &m,
            );
            if let Some((k, picker)) = picked {
                apply_grain_choice(b, row_i, scatter_tool, k, &picker);
            }
            y = layout.grain_strength(ui, y, b, row_i);
            if open {
                let mut rows = DetailRows {
                    ui,
                    m,
                    x: x0,
                    y,
                    w,
                    section: if row_i == 0 { "shape" } else { "texture" },
                };
                rows.grain(b, row_i == 1);
                y = rows.y;
            }
        }
        y
    }

    fn mixing_rows(
        &mut self,
        ui: &mut Ui,
        icons: &Icons,
        layout: &BrushLayout<'_>,
        columns: &SliderColumns,
        mut y: f32,
        b: &mut BrushParams,
    ) -> f32 {
        let BrushLayout {
            p,
            m,
            s,
            x0,
            w,
            tool,
            ..
        } = *layout;
        let SliderColumns {
            ctl_x,
            bar_x,
            bar_w,
            bh,
            ..
        } = *columns;
        // the mixing tools' rows
        if tool.mixes() {
            let section = r(x0, y, w, bh);
            if ui
                .interact(section, Id::unique("sumi-mixing-section"), Sense::click())
                .clicked()
            {
                self.tool_ui.mixing_closed = !self.tool_ui.mixing_closed;
            }
            let center = pos2(x0 + 5.0 * s, y + bh * 0.5);
            if self.tool_ui.mixing_closed {
                paint::tri_right(p, center, 9.0 * s, t::TEXT);
            } else {
                paint::tri_down(p, center, 9.0 * s, t::TEXT);
            }
            paint::text_at(p, x0 + 13.0 * s, center.y, tr("混色"), m.font, t::TEXT);
            y += (19.0 * s).round();
        }
        if tool.mixes() && !self.tool_ui.mixing_closed {
            let pitch = (19.0 * s).round();
            let rows: Vec<(&str, u8)> = if tool == ToolKind::Marker {
                vec![(tr("混色"), 0), (tr("色延伸"), 2)]
            } else {
                vec![
                    (tr("混色"), 0),
                    (tr("水分量"), 1),
                    (tr("色延伸"), 2),
                    ("", 3),
                    (tr("模糊笔压"), 4),
                ]
            };
            for (label, k) in rows {
                columns.row(layout, label, y);
                match k {
                    0 => {
                        if pressure_toggle(
                            ui,
                            icons,
                            r(ctl_x, y, bh, bh),
                            b.blend_by_pressure,
                            Id::unique("sumi-blend-pressure"),
                        ) {
                            b.blend_by_pressure = !b.blend_by_pressure;
                        }
                        let txt = format!("{:.0}", b.blending * 100.0);
                        if let Some(f) = widgets::value_bar(
                            ui,
                            r(bar_x, y, bar_w, bh),
                            Id::unique("sumi-blend-v"),
                            b.blending,
                            &txt,
                            true,
                            &m,
                        ) {
                            b.blending = (f * 100.0).round() / 100.0;
                        }
                    }
                    1 => {
                        if widgets::check_box(
                            ui,
                            pos2(ctl_x, y),
                            "",
                            b.details
                                .dilution_by_pressure
                                .unwrap_or(b.blend_by_pressure),
                            true,
                            Id::unique("sumi-dil-c"),
                            &m,
                        )
                        .0
                        .clicked()
                        {
                            b.details.dilution_by_pressure = Some(
                                !b.details
                                    .dilution_by_pressure
                                    .unwrap_or(b.blend_by_pressure),
                            );
                        }
                        let txt = format!("{:.0}", b.dilution * 100.0);
                        if let Some(f) = widgets::value_bar(
                            ui,
                            r(bar_x, y, bar_w, bh),
                            Id::unique("sumi-dil"),
                            b.dilution,
                            &txt,
                            true,
                            &m,
                        ) {
                            b.dilution = (f * 100.0).round() / 100.0;
                        }
                    }
                    2 => {
                        let txt = format!("{:.0}", b.persistence * 100.0);
                        if let Some(f) = widgets::value_bar(
                            ui,
                            r(bar_x, y, bar_w, bh),
                            Id::unique("sumi-pers"),
                            b.persistence,
                            &txt,
                            true,
                            &m,
                        ) {
                            b.persistence = (f * 100.0).round() / 100.0;
                        }
                    }
                    3 => {
                        if widgets::check_box(
                            ui,
                            pos2(bar_x, y),
                            tr("保持不透明度"),
                            b.details.keep_opacity,
                            true,
                            Id::unique("sumi-keep-a"),
                            &m,
                        )
                        .0
                        .clicked()
                        {
                            b.details.keep_opacity = !b.details.keep_opacity;
                        }
                    }
                    _ => {
                        let txt = format!("... {:.0}%", b.blur_pressure * 100.0);
                        if let Some(f) = widgets::value_bar(
                            ui,
                            r(bar_x, y, bar_w, bh),
                            Id::unique("sumi-blurp"),
                            b.blur_pressure,
                            &txt,
                            true,
                            &m,
                        ) {
                            b.blur_pressure = (f * 100.0).round() / 100.0;
                            b.blend_by_pressure = true;
                        }
                    }
                }
                y += pitch;
            }
            y += (2.0 * s).round();
        }
        y
    }

    pub(in crate::app) fn brush_options_enabled(&self) -> bool {
        use crate::app::pen::PenTool;
        self.tool.canvas().is_none()
            && self.doc.transform.is_none()
            && self.selected_grid().is_none()
            && !(self.pen_active()
                && matches!(
                    self.path_tool(),
                    PenTool::Recolor | PenTool::Edit | PenTool::Pressure
                ))
    }

    pub(super) fn tool_buttons(&mut self, ui: &mut Ui, icons: &Icons, area: Rect) {
        let s = self.metrics.scale;
        let (x0, by, w, btn_h) = (area.left(), area.top(), area.width(), area.height());
        let bw = (25.0 * s).round();
        let enabled = self.brush_options_enabled();
        let p = ui.painter().clone();
        let toggle = r(x0, by, bw, btn_h);
        let id = Id::unique("sumi-tool-options");
        let on = self.tool_options_pressed();
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let resp = ui
            .interact(toggle, id, sense)
            .on_hover_text(tr("显示或隐藏工具首选项"));
        paint::sai_box(&p, toggle, if on { &paint::SELECTED } else { &paint::FLAT });
        if enabled && resp.clicked() {
            self.floating.tool_options = !on;
            if let Some(origin) = ui.input(|i| i.viewport().inner_rect.map(|r| r.min)) {
                self.floating
                    .place_tool_options(origin + toggle.min.to_vec2(), s);
            }
        }
        // 还原 and 记录 at the right (SAI: no frame; ink centres 38 px apart)
        let record = r(x0 + w - bw, by, bw, btn_h);
        let recall = r(x0 + w - (63.0 * s).round(), by, bw, btn_h);
        let red = self.recall_is_on();
        let can_recall = enabled && (red || self.recall_target().is_some());
        let ink = if enabled {
            Color32::from_gray(0x59)
        } else {
            t::TEXT_DISABLED
        };
        icons.draw_in(&p, Icon::ToolOptions, toggle, ink);
        let recall_ink = match (red, can_recall) {
            (true, true) => t::NOTICE_TEXT,
            (false, true) => ink,
            (_, false) => t::TEXT_DISABLED,
        };
        icons.draw_in(&p, Icon::ToolRecall, recall, recall_ink);
        icons.draw_in(&p, Icon::ToolRecord, record, ink);
        if ui
            .interact(
                recall,
                Id::unique("sumi-tool-recall"),
                if can_recall {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            )
            .on_hover_text(tr(
                "还原已记录的工具设置。\n按钮图标显示为红色时，再次单击可撤销还原。",
            ))
            .clicked()
            && can_recall
        {
            self.recall_tool_settings();
        }
        if ui
            .interact(record, Id::unique("sumi-tool-record"), sense)
            .on_hover_text(tr("记录工具的当前设置。"))
            .clicked()
        {
            self.tool_question = Some(ToolQuestion::Record(self.tool_slot()));
        }
    }
}

impl SliderColumns {
    fn row(&self, layout: &BrushLayout<'_>, label: &str, y: f32) -> f32 {
        let Self { lx, col, bh, .. } = *self;
        let BrushLayout { p, m, .. } = *layout;
        paint::text_fit(p, lx, y + bh / 2.0, col - 2.0, label, m.font, t::TEXT)
    }
}

impl BrushLayout<'_> {
    fn slider_columns(&self, ui: &Ui) -> SliderColumns {
        let Self { m, s, x0, w, .. } = *self;
        // parameter rows
        let lx = x0 + (3.0 * s).round();
        // SAI's 72 px label column, wider for a longer language (at most
        // 55 % of the panel, keeping the bars usable, with a letter's gap
        // before the controls)
        let col = paint::label_column(
            ui.ctx(),
            &[
                tr("画笔大小"),
                tr("最小大小"),
                tr("画笔浓度"),
                tr("最小浓度"),
                tr("不透明度"),
                tr("混色"),
                tr("水分量"),
                tr("色延伸"),
                tr("模糊笔压"),
                tr("吸管方式"),
            ],
            m.font,
            (72.0 * s).round(),
            (9.0 * s).round(),
            (w * 0.55).round(),
        );
        let ctl_x = lx + col;
        let bar_x = ctl_x + (19.0 * s).round();
        let bar_w = x0 + w - bar_x - (3.0 * s).round();
        let short_w = bar_w - (20.0 * s).round();
        let bh = (15.0 * s).round();
        SliderColumns {
            lx,
            col,
            ctl_x,
            bar_x,
            bar_w,
            short_w,
            bh,
        }
    }

    fn density_rows(
        &self,
        ui: &mut Ui,
        icons: &Icons,
        columns: &SliderColumns,
        mut y: f32,
        b: &mut BrushParams,
    ) -> f32 {
        let Self { p, m, s, .. } = *self;
        let SliderColumns {
            ctl_x,
            bar_x,
            bar_w,
            short_w,
            bh,
            ..
        } = *columns;
        // 画笔浓度
        let pixel_pen = b.tool == ToolKind::PixelPen;
        let (label, fraction, txt) = if pixel_pen {
            (
                tr("不透明度"),
                f32::from(b.details.pixel_opacity) / 255.0,
                b.details.pixel_opacity.to_string(),
            )
        } else {
            (
                tr("画笔浓度"),
                b.density,
                format!("{:.0}", b.density * 100.0),
            )
        };
        columns.row(self, label, y);
        let dr = r(bar_x, y, bar_w, bh);
        if let Some(f) =
            widgets::value_bar(ui, dr, Id::unique("sumi-density"), fraction, &txt, true, &m)
        {
            if pixel_pen {
                b.details.pixel_opacity = (f * 255.0).round() as u8;
            } else {
                b.density = (f * 100.0).round() / 100.0;
            }
        }
        // SAI fills the density bar with a 6-px checkerboard
        let inner = paint::snap(dr.shrink(2.0));
        let fw = (inner.width() * fraction.clamp(0.0, 1.0)).round();
        let cell = (6.0 * s).round();
        let mut cy = 0.0;
        while cy < inner.height() {
            let mut cx = 0.0;
            while cx < fw {
                let dark = ((cx / cell) as i32 + (cy / cell) as i32) % 2 == 0;
                let c = if dark {
                    Color32::from_gray(0xc0)
                } else {
                    Color32::from_gray(0xd0)
                };
                px(
                    p,
                    inner.min.x + cx,
                    inner.min.y + cy,
                    cell.min(fw - cx),
                    cell.min(inner.height() - cy),
                    c,
                );
                cx += cell;
            }
            cy += cell;
        }
        let tw = paint::text_width(ui.ctx(), &txt, m.font);
        paint::text_at(
            p,
            inner.max.x - 2.0 - tw,
            inner.center().y,
            &txt,
            m.font,
            t::TEXT,
        );
        y += (18.0 * s).round();

        // 最小浓度
        columns.row(self, tr("最小浓度"), y);
        if pressure_toggle(
            ui,
            icons,
            r(ctl_x, y, bh, bh),
            b.density_by_pressure,
            Id::unique("sumi-p-density"),
        ) {
            b.density_by_pressure = !b.density_by_pressure;
        }
        let txt = format!("{:.0}%", b.min_density * 100.0);
        if let Some(f) = widgets::value_bar(
            ui,
            r(bar_x, y, short_w, bh),
            Id::unique("sumi-min-density"),
            b.min_density,
            &txt,
            b.density_by_pressure,
            &m,
        ) {
            b.min_density = (f * 100.0).round() / 100.0;
        }
        y += bh + (6.0 * s).round();
        y
    }

    fn pixel_picker_row(
        &self,
        ui: &mut Ui,
        columns: &SliderColumns,
        mut y: f32,
        b: &mut BrushParams,
    ) -> f32 {
        let Self { p, m, s, ch, .. } = *self;
        let SliderColumns {
            lx,
            col,
            ctl_x,
            short_w,
            ..
        } = *columns;
        if b.tool == ToolKind::PixelPen {
            // in the label column like the slider rows, fitted if longer
            paint::text_fit(
                p,
                lx,
                y + ch * 0.5,
                col - 2.0,
                tr("吸管方式"),
                m.font,
                t::TEXT,
            );
            let index = usize::from(b.details.layer_argb);
            if let Some(choice) = widgets::combo(
                ui,
                r(ctl_x, y, short_w, ch),
                Id::unique("pixel-picker-mode"),
                [tr("正常"), tr("图层 ARGB")][index],
                &[
                    DropItem::Text(tr("正常").into()),
                    DropItem::Text(tr("图层 ARGB").into()),
                ],
                Some(index),
                true,
                &m,
            ) {
                b.details.layer_argb = choice == 1;
            }
            y += ch + 4.0 * s;
        }
        y
    }

    fn grain_strength(&self, ui: &mut Ui, mut y: f32, b: &mut BrushParams, row_i: usize) -> f32 {
        let Self {
            p, m, s, x0, w, ch, ..
        } = *self;
        let rb = r(
            x0 + (134.0 * s).round(),
            y + 1.0,
            w - (134.0 * s).round() - (3.0 * s).round(),
            ch - 2.0,
        );
        let strength = if row_i == 0 {
            if b.details.image_shape {
                Some(b.details.image_density)
            } else {
                b.shape
                    .as_ref()
                    .filter(|sh| sh.kind == ShapeKind::Blot)
                    .map(|sh| sh.strength)
            }
        } else {
            b.texture.as_ref().map(|tx| tx.strength)
        };
        let on = strength.is_some();
        let v = strength.unwrap_or(0.0);
        let txt = if on {
            format!("{:.0}", v * 100.0)
        } else {
            String::new()
        };
        if let Some(f) =
            widgets::value_bar(ui, rb, Id::unique(("sumi-grain-v", row_i)), v, &txt, on, &m)
        {
            let f = (f * 100.0).round() / 100.0;
            if row_i == 0 {
                if b.details.image_shape {
                    b.details.image_density = f;
                } else if let Some(sh) = &mut b.shape {
                    sh.strength = f;
                }
            } else if let Some(tx) = &mut b.texture {
                tx.strength = f;
            }
        }
        paint::text_fit(
            p,
            rb.min.x + 4.0,
            rb.center().y,
            rb.width() - 6.0,
            if row_i == 0 && b.details.image_shape {
                tr("浓度")
            } else {
                tr("强度")
            },
            m.font,
            if on { t::TEXT } else { t::TEXT_DISABLED },
        );
        y += ch + (3.0 * s).round();
        y
    }

    fn effect_rows(&self, ui: &mut Ui, mut y: f32, b: &mut BrushParams) -> f32 {
        let Self { p, m, s, x0, w, .. } = *self;
        px(p, x0, y, w, 1.0, t::SEPARATOR);
        y += (4.0 * s).round();

        let mut rows = DetailRows {
            ui,
            m,
            x: x0,
            y,
            w,
            section: "effect",
        };
        rows.effects(b);
        rows.y
    }
}

fn apply_grain_choice(
    b: &mut BrushParams,
    row_i: usize,
    scatter_tool: bool,
    k: usize,
    picker: &AssetPicker<'_>,
) {
    if row_i == 0 && scatter_tool {
        if k == 0 {
            b.scatter.get_or_insert_with(Default::default).shape.clear();
            b.details.scatter_hardness.get_or_insert(100);
        } else if let Some((_, name)) = picker.asset(k) {
            // SAI applies the picture's own initial settings
            match sumi_core::scatter::preset_for(name) {
                Some((sc, density, size)) => {
                    b.scatter = Some(Box::new(sc));
                    if let Some(d) = density {
                        b.density = d.clamp(0.01, 1.0);
                    }
                    if let Some(s) = size {
                        b.size = s.clamp(0.1, 5000.0);
                    }
                }
                None => {
                    b.scatter.get_or_insert_with(Default::default).shape = name.to_owned();
                }
            }
        }
    } else if row_i == 0 {
        let asset = picker.asset(k);
        b.details.image_shape = matches!(asset, Some((Kind::BrushShape, _)));
        if let Some((Kind::BrushShape, name)) = asset {
            let (settings, density) = sumi_core::scatter::brush_shape_preset(name);
            b.scatter = Some(Box::new(settings));
            b.details.image_density = density;
            b.shape = None;
        } else {
            b.scatter = None;
            let previous = b.shape.take();
            b.shape = asset.map(|(kind, name)| BrushShape {
                kind: if kind == Kind::Bristle {
                    ShapeKind::Bristle
                } else {
                    ShapeKind::Blot
                },
                name: name.to_owned(),
                strength: previous.as_ref().map_or(1.0, |sh| sh.strength),
                scale: previous.as_ref().map_or(100, |sh| sh.scale),
                bristle: previous.map(|sh| sh.bristle).unwrap_or_default(),
            });
        }
    } else {
        let keep = b.texture.clone();
        let base = |name| BrushTexture {
            name,
            strength: keep.as_ref().map_or(0.95, |tx| tx.strength),
            scale: keep.as_ref().map_or(100, |tx| tx.scale),
            by_min_density: keep.as_ref().is_none_or(|tx| tx.by_min_density),
        };
        b.texture = match k {
            0 => None,
            1 => Some(base(None)),
            k => picker.asset(k).map(|(_, name)| base(Some(name.into()))),
        };
    }
}
