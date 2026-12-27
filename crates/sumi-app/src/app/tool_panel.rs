//! Tool-set tabs, fixed tools, colour controls, custom tool grid, brush
//! preview, blend mode, hardness, parameter rows and brush-size grid.
//!
//! At 100% scale, tabs are 39×17 px (40 apart), fixed tools 25×25 px (26
//! apart) and colour squares 29×29 px. Tool grid cells are 44×33 px with
//! 1-px #e0e0e0 lines. The preview is 55 px tall with a 16-px checkerboard.
//! Hardness buttons are 17×15 px, value bars 104×15 px (84 px wide for the
//! minimum rows) and size cells 35×34 px.
//!
//! Only the tools sumi has are active; the others are listed greyed out.
//! The move / selection / wand / bucket / picker options are still egui
//! widgets under the grid.

mod brush_area;
mod cells;
mod detail_rows;
mod grid;
mod helpers;
mod preview;
mod size_grid;
mod tabs;
mod vectorize;
mod window;

use self::cells::Sel;
use crate::app::{App, CanvasTool};
use crate::i18n::{tr, trc};
use crate::ui::icons::{Icon, Icons};
use crate::ui::paint::{self, px, r};
use crate::ui::theme as t;
use crate::ui::widgets;
use eframe::egui::{Color32, Id, Rect, Sense, Ui, pos2};
use std::collections::HashMap;
use sumi_core::ToolKind;

const FIXED_TOOLS: [(Icon, Option<Sel>); 10] = [
    (Icon::ToolSelect, Some(Sel::Canvas(CanvasTool::Rect))),
    (Icon::ToolLasso, Some(Sel::Canvas(CanvasTool::Lasso))),
    (Icon::ToolWand, Some(Sel::Canvas(CanvasTool::Wand))),
    (Icon::ToolShape, Some(Sel::Canvas(CanvasTool::Shape))),
    (Icon::ToolText, Some(Sel::Canvas(CanvasTool::Text))),
    (Icon::ToolMove, Some(Sel::Canvas(CanvasTool::Move))),
    (Icon::ToolZoom, Some(Sel::Canvas(CanvasTool::Zoom))),
    (Icon::ToolRotate, Some(Sel::Canvas(CanvasTool::Rotate))),
    (Icon::ToolHand, Some(Sel::Canvas(CanvasTool::Hand))),
    (Icon::ToolPicker, Some(Sel::Canvas(CanvasTool::Picker))),
];

fn group_names(shape: bool, pen: bool, extra: &[String]) -> Vec<String> {
    if shape {
        vec![trc("标签页", "基本").into()]
    } else if pen {
        [trc("标签页", "基本"), trc("标签页", "二值"), "Ver.1"]
            .map(String::from)
            .to_vec()
    } else {
        [
            trc("标签页", "基本"),
            trc("标签页", "二值"),
            "Ver.1",
            trc("标签页", "画具风"),
        ]
        .into_iter()
        .map(String::from)
        .chain(extra.iter().cloned())
        .collect()
    }
}

/// A tool grid height at 100% scale within its limits: one row at least,
/// and not so high that the tool options below it have no room.
pub(crate) fn tool_grid_height(h: f32) -> f32 {
    use crate::ui::config::{TOOL_GRID_HEIGHT, TOOL_GRID_MIN};
    if h.is_finite() {
        h.clamp(TOOL_GRID_MIN, 600.0)
    } else {
        TOOL_GRID_HEIGHT
    }
}

/// SAI's brush-size list.
pub const SIZES: [f32; 45] = [
    0.7, 0.8, 1.0, 1.5, 2.0, 2.3, 2.6, 3.0, 3.5, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 12.0, 14.0,
    16.0, 20.0, 25.0, 30.0, 35.0, 40.0, 50.0, 60.0, 70.0, 80.0, 100.0, 120.0, 160.0, 200.0, 250.0,
    300.0, 350.0, 400.0, 450.0, 500.0, 600.0, 700.0, 800.0, 1000.0, 1200.0, 1600.0, 2000.0,
];

#[derive(Default)]
pub struct ToolPanel {
    /// The tool grid's right-click menu and the cell it is for.
    pub context: crate::ui::menu::MenuState,
    context_cell: Option<usize>,
    /// The tool-set tabs' right-click menu and the tab it is for.
    pub tab_context: crate::ui::menu::MenuState,
    context_tab: Option<usize>,
    /// 属性 of a tool set: which set, and the name being edited.
    pub tab_rename: Option<(usize, String)>,
    /// The 形状 / 纹理 sections opened with their triangle (SAI shows
    /// 倍率 and more there).
    grain_open: [bool; 2],
    preview: Option<preview::Preview>,
    /// The 矢量化 section of the pen tools is closed.
    vector_closed: bool,
    mixing_closed: bool,
    /// The tool identified when its properties were opened, and its draft.
    pub props: Option<ToolProps>,
    pub set: usize,
    grid_scroll: f32,
    size_scroll: f32,
    mult: HashMap<ToolKind, f32>,
    /// Scroll offset and content height of the whole middle column.
    pub col_scroll: f32,
    pub col_content: f32,
}

impl ToolPanel {
    /// Opens or closes the 形状 / 纹理 sections (self-test layout checks).
    pub(crate) fn set_grain_open(&mut self, open: bool) {
        self.grain_open = [open; 2];
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum PropertyTarget {
    Custom(u64),
    Brush(ToolKind),
    Selection(bool),
    Pen(super::pen::PenTool),
}

/// The tool properties dialog edits a draft until confirmation.
#[derive(Clone, Debug)]
pub struct ToolProps {
    pub(super) target: PropertyTarget,
    pub smoothing: Option<usize>,
    pub name: String,
    /// The name the dialog opened with (see `ToolText::validated`).
    pub(super) opened_name: String,
    pub note: String,
    pub draft: sumi_core::BrushParams,
}

impl App {
    pub(super) fn tool_ui_mults(&self) -> Vec<(ToolKind, f32)> {
        self.tool_ui.mult.iter().map(|(k, v)| (*k, *v)).collect()
    }

    pub(super) fn set_tool_ui_mults(&mut self, m: &[(ToolKind, f32)]) {
        self.tool_ui.mult = m.iter().copied().collect();
    }
}

impl App {
    /// The tool panel from `top`; `bottom` is where the column ends (the
    /// size grid grows to fill it). Returns the content bottom.
    pub fn tool_panel_sai(&mut self, ui: &mut Ui, x0: f32, top: f32, w: f32, bottom: f32) -> f32 {
        let mut locked = ui.new_child(
            eframe::egui::UiBuilder::new()
                .max_rect(ui.max_rect())
                .id_salt("mcp-edit-lock"),
        );
        if self.mcp_running() {
            locked.disable();
        }
        let ui = &mut locked;
        let m = self.metrics;
        let s = m.scale;
        let p = ui.painter().clone();
        let Some(icons) = self.icons.take() else {
            return top;
        };
        let mut y = top + (6.0 * s).round();

        // tool-set tabs
        let (tw, th) = ((39.0 * s).round(), (17.0 * s).round());
        // a pen layer shows its three groups (SAI)
        let on_pen = self.pen_layer().is_some();
        let names = group_names(self.shape_layer(), on_pen, &self.extra_sets);
        // A saved tab can outlive its tool set (tools.json replaced by hand).
        if self.tool_ui.set >= 4 + self.extra_sets.len() {
            self.tool_ui.set = 0;
        }
        let shown = if self.shape_layer() {
            0
        } else if on_pen {
            self.pen.tab
        } else {
            self.tool_ui.set
        };
        // SAI's four tabs, then imported tool groups, five per row
        let per_row = 5;
        for (i, name) in names.iter().map(String::as_str).enumerate() {
            let (col, row_i) = (i % per_row, i / per_row);
            let rect = r(
                x0 + col as f32 * (tw + 1.0),
                y + row_i as f32 * (th + 1.0),
                tw,
                th,
            );
            // One response for both buttons: a second widget on the same
            // rect would take every click (egui gives it to the top one).
            let tab_resp =
                widgets::flat_button(ui, rect, shown == i, Id::unique(("sumi-toolset", i)));
            if tab_resp.clicked() {
                if on_pen {
                    self.pen.tab = i;
                } else {
                    self.tool_ui.set = i;
                }
                self.tool_ui.grid_scroll = 0.0;
            }
            // SAI: 新建组 / 删除组 / 属性 on a tab
            if !on_pen
                && tab_resp.secondary_clicked()
                && let Some(pos) = tab_resp.interact_pointer_pos()
            {
                self.tool_ui.context_tab = Some(i);
                self.tool_ui.tab_context.open_at(pos);
            }
            // long group names are cut to the tab
            let clip = p.with_clip_rect(rect.shrink(1.0));
            let tw2 = paint::text_width(ui.ctx(), name, m.font_small);
            paint::text_at(
                &clip,
                (rect.center().x - tw2 / 2.0).max(rect.min.x + 2.0),
                rect.center().y,
                name,
                m.font_small,
                t::TEXT,
            );
        }
        let tab_rows = names.len().div_ceil(per_row) as f32;
        y += tab_rows * (th + 1.0) - 1.0 + (6.0 * s).round();

        // fixed tools (2 × 5) and the colours
        let fb = (25.0 * s).round();

        let cur = self.current_sel();
        for (i, (icon, sel)) in FIXED_TOOLS.into_iter().enumerate() {
            let rect = r(
                x0 + (i % 5) as f32 * (fb + 1.0),
                y + (i / 5) as f32 * (fb + 1.0),
                fb,
                fb,
            );
            let on = sel == Some(cur);
            let resp = widgets::flat_button(ui, rect, on, Id::unique(("sumi-fixed", i)));
            let tint = if sel.is_some() {
                Color32::WHITE
            } else {
                Color32::from_white_alpha(70)
            };
            icons.draw_in(&p, icon, rect, tint);
            if resp.clicked()
                && let Some(sel) = sel
            {
                self.select(sel);
            }
        }
        self.colour_squares(ui, &icons, x0 + (150.0 * s).round(), y);
        y += 2.0 * fb + 1.0 + (3.0 * s).round();

        // the tool grid, as high as its splitter was dragged (at least
        // one row)
        let grid_h = (tool_grid_height(self.ui_cfg.tool_grid_height) * s).round();
        let grid = r(x0, y, w, grid_h);
        self.tool_grid(ui, &icons, grid, &names);
        y = grid.max.y + (3.0 * s).round();
        let delta = widgets::splitter(
            ui,
            r(x0, y, w, 1.0),
            Id::unique("sumi-tool-grid-resize"),
            false,
            &m,
        );
        if delta != 0.0 {
            self.ui_cfg.tool_grid_height = tool_grid_height((grid_h + delta) / s);
        }
        y += (4.0 * s).round();

        let pressure_options =
            self.pen_active() && self.path_tool() == super::pen::PenTool::Pressure;
        let brush_tool = self.tool.canvas().is_none() && !pressure_options;
        if self.selected_perspective_ruler().is_some() {
            y = self.perspective_ruler_options(
                ui,
                Rect::from_min_max(pos2(x0, y), pos2(x0 + w, bottom)),
            );
        } else if self.selected_grid().is_some() {
            y = self.grid_options(ui, Rect::from_min_max(pos2(x0, y), pos2(x0 + w, bottom)));
        } else if brush_tool && self.doc.transform.is_none() {
            y = self.brush_area(ui, &icons, x0, y, w, bottom);
        } else {
            let area = Rect::from_min_max(pos2(x0, y), pos2(x0 + w, bottom));
            y = self.tool_options(ui, area);
        }
        let h = (19.0 * s).round();
        let by = (bottom - h).max(y + (3.0 * s).round());
        self.tool_buttons(ui, &icons, r(x0, by, w, h));
        self.icons = Some(icons);
        by + h
    }

    /// Foreground over background colour, the swap arrow and the
    /// transparent-colour button.
    fn colour_squares(&mut self, ui: &mut Ui, icons: &Icons, x: f32, y: f32) {
        let s = self.metrics.scale;
        let p = ui.painter().clone();
        let sq = (29.0 * s).round();
        let fg = r(x, y, sq, sq);
        let bg = r(x + (22.0 * s).round(), y + (22.0 * s).round(), sq, sq);
        for (rect, c) in [(bg, self.bg_color), (fg, self.color)] {
            paint::fill(&p, rect, t::PANEL);
            paint::frame(&p, rect, Color32::from_gray(0xc0));
            let inner = rect.shrink(2.0);
            if rect == fg && self.transparent_paint {
                // the transparent colour: a checkerboard
                let hw = (inner.width() / 2.0).floor();
                paint::fill(&p, inner, Color32::WHITE);
                px(
                    &p,
                    inner.min.x,
                    inner.min.y,
                    hw,
                    hw,
                    Color32::from_gray(0xcc),
                );
                px(
                    &p,
                    inner.min.x + hw,
                    inner.min.y + hw,
                    inner.width() - hw,
                    inner.height() - hw,
                    Color32::from_gray(0xcc),
                );
            } else {
                paint::fill(&p, inner, Color32::from_rgb(c.0[0], c.0[1], c.0[2]));
            }
        }
        // The foreground and background squares each open their own colour dialog, as in SAI 2.
        if ui
            .interact(bg, Id::unique("sumi-bg-color"), Sense::click())
            .on_hover_text(tr("更改背景色"))
            .clicked()
        {
            self.edit_background();
        }
        if ui
            .interact(fg, Id::unique("sumi-fg-color"), Sense::click())
            .on_hover_text(tr("更改前景色"))
            .clicked()
        {
            self.edit_foreground();
        }
        let sw = r(x + (35.0 * s).round(), y + (3.0 * s).round(), 13.0, 13.0);
        icons.draw(&p, Icon::SwapColors, sw.min, Color32::WHITE);
        if ui
            .interact(sw.expand(2.0), Id::unique("sumi-swap"), Sense::click())
            .clicked()
        {
            self.swap_colors();
        }
        let tb = r(
            x,
            y + (32.0 * s).round(),
            (19.0 * s).round(),
            (19.0 * s).round(),
        );
        if widgets::flat_icon_toggle(
            ui,
            icons,
            tb,
            Icon::LockAlpha,
            self.transparent_paint,
            Id::unique("sumi-transparent"),
        )
        .clicked()
        {
            self.toggle_transparent();
        }
    }
}
