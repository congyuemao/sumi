//! Tool-grid drawing, selection, and context menu.

use super::ToolProps;
use super::cells::{Cell, Sel, pen_set, shape_set, tool_set};
use crate::app::App;
use crate::app::pen::{PenKind, PenMode, PenState, PenTool};
use crate::app::tools_store::{CustomTool, ToolCategory, ToolRole};
use crate::i18n::tr;
use crate::ui::icons::{Icon, Icons};
use crate::ui::menu::Entry;
use crate::ui::paint::{self, BoxStyle, r};
use crate::ui::theme as t;
use crate::ui::widgets;
use eframe::egui::{self, Color32, Id, Rect, Sense, Ui, pos2};
use sumi_core::ToolKind;

impl App {
    /// Imported freehand pens occupy free cells in the existing linework groups.
    pub(in crate::app) fn free_linework_cell(&self, set: usize) -> Option<usize> {
        let start = pen_set(set).len();
        (start..4096).find(|&cell| {
            !self
                .custom_tools
                .iter()
                .any(|t| t.category() == ToolCategory::Pen && t.set == set && t.cell == cell)
        })
    }

    /// The group shown in the grid: the shape layer has only 基本.
    pub(in crate::app) fn grid_set(&self) -> usize {
        match self.grid_category() {
            ToolCategory::Shape => 0,
            ToolCategory::Pen => self.pen.tab,
            ToolCategory::Raster => self.tool_ui.set,
        }
    }

    /// The factory cells of a category's group.
    fn grid_base(category: ToolCategory, set: usize) -> Vec<Cell> {
        match category {
            ToolCategory::Shape => shape_set(),
            ToolCategory::Pen => pen_set(set),
            ToolCategory::Raster => tool_set(set),
        }
    }

    pub(super) fn current_sel(&self) -> Sel {
        if self.pen_active() {
            return Sel::Line(
                self.path_tool(),
                if self.shape_layer() {
                    crate::app::pen::PenMode::Basic
                } else {
                    self.pen.mode
                },
            );
        }
        match (self.canvas_tool, self.sel_pen) {
            (Some(c), _) => Sel::Canvas(c),
            (None, Some(e)) => Sel::Pen(e),
            (None, None) => Sel::Brush(self.tool),
        }
    }

    pub(super) fn ver1_selection_tool(&self, eraser: bool) -> Option<usize> {
        self.custom_index(CustomTool::factory_selection_uid(eraser))
            .filter(|&i| {
                self.custom_tools[self.source_index(i)].role
                    == Some(ToolRole::SelectionPen { eraser })
            })
    }

    pub(super) fn select(&mut self, s: Sel) {
        self.finish_text(true);
        match s {
            Sel::Brush(k) => self.set_brush_tool(k),
            Sel::Preset(set, cell) => self.select_builtin_preset(set, cell),
            Sel::Canvas(c) => self.set_canvas_tool(c),
            Sel::Pen(e) => {
                self.sel_pen = Some(e);
                self.active_custom = None;
                self.canvas_tool = None;
                // SAI's Ver.1 linework cells share the factory raster selection tools.
                if self.pen_layer().is_some()
                    && self.pen.tab == 2
                    && !self.shape_layer()
                    && let Some(i) = self.ver1_selection_tool(e)
                {
                    let raster_set = self.tool_ui.set;
                    self.select_custom(i);
                    self.tool_ui.set = raster_set;
                }
            }
            Sel::Line(t, m) => self.select_pen_tool(t, m),
        }
    }

    pub(crate) fn open_tool_properties(&mut self, base_name: &str) {
        use super::PropertyTarget;
        let (target, name, note) = if let Some(i) = self.active_custom {
            let cell = &self.custom_tools[i];
            (
                PropertyTarget::Custom(cell.uid),
                cell.name.clone(),
                cell.note.clone(),
            )
        } else {
            let target = if let Some(eraser) = self.sel_pen {
                PropertyTarget::Selection(eraser)
            } else if self.pen_active() {
                PropertyTarget::Pen(self.pen.tool)
            } else {
                PropertyTarget::Brush(self.tool)
            };
            (target, base_name.to_owned(), String::new())
        };
        self.tool_ui.props = Some(ToolProps {
            target,
            name,
            note,
            smoothing: self
                .active_source()
                .and_then(|i| self.custom_tools[i].smoothing),
            draft: self.brush().clone(),
        });
    }

    pub(super) fn tool_grid(&mut self, ui: &mut Ui, icons: &Icons, grid: Rect, sets: &[String]) {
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
        let (cw, ch) = ((45.0 * s).round(), (34.0 * s).round());
        // pen and shape layers have their own tools and custom tools
        let category = self.grid_category();
        let on_pen = category != ToolCategory::Raster;
        let set = self.grid_set();
        let base = Self::grid_base(category, set);
        // custom tools fill the free cells; one empty row stays at the end
        let last_custom = self
            .custom_tools
            .iter()
            .filter(|c| c.set == set && c.category() == category)
            .map(|c| c.cell + 1)
            .max()
            .unwrap_or(0);
        let n = (base.len().max(last_custom).div_ceil(4) + 1) * 4;
        let rows = (n / 4) as f32;
        let total = rows * ch + 1.0;
        if let Some(v) = widgets::scroll_bar(
            ui,
            sb,
            Id::unique("sumi-grid-scroll"),
            true,
            total,
            area.height(),
            self.tool_ui.grid_scroll,
        ) {
            self.tool_ui.grid_scroll = v;
        }
        if ui
            .ctx()
            .pointer_hover_pos()
            .is_some_and(|q| area.contains(q))
        {
            let d = ui.input(|i| i.smooth_scroll_delta.y);
            self.tool_ui.grid_scroll =
                (self.tool_ui.grid_scroll - d).clamp(0.0, (total - area.height()).max(0.0));
        }
        let clip = p.with_clip_rect(area);
        paint::fill(&clip, area, Color32::from_gray(0xe0));
        let cur = self.current_sel();
        for i in 0..n {
            let x = area.min.x + 1.0 + (i % 4) as f32 * cw;
            let y = area.min.y + 1.0 + (i / 4) as f32 * ch - self.tool_ui.grid_scroll;
            let rect = r(x, y, cw - 1.0, ch - 1.0);
            let vis = rect.intersect(area);
            if !vis.is_positive() {
                continue;
            }
            let base_cell = base
                .get(i)
                .filter(|c| !c.name.is_empty() && !matches!(c.tool, Some(Sel::Preset(..))));
            let custom = if base_cell.is_none() {
                self.custom_tools
                    .iter()
                    .position(|c| c.set == set && c.cell == i && c.category() == category)
            } else {
                None
            };
            let resp = ui.interact(vis, Id::unique(("sumi-grid", set, i)), Sense::click());
            if resp.clicked() {
                match (base_cell.and_then(|c| c.tool), custom) {
                    (Some(sel), _) => self.select(sel),
                    (None, Some(k)) => self.select_custom(k),
                    _ => {}
                }
            }
            // Empty cells answer right-click only where the menu can add a
            // tool there (the shape panel's 新建工具).
            let empty = base_cell.is_none() && custom.is_none();
            if resp.secondary_clicked()
                && (!empty || category == ToolCategory::Shape)
                && let Some(pos) = resp.interact_pointer_pos()
            {
                self.tool_ui.context_cell = Some(i);
                self.tool_ui.context.open_at(pos);
            }
            let (name, note, icon, blue, enabled, selected): (
                String,
                String,
                Option<Icon>,
                bool,
                bool,
                bool,
            ) = match (base_cell, custom) {
                (Some(c), _) => (
                    c.name.to_string(),
                    String::new(),
                    c.icon,
                    c.blue,
                    c.tool.is_some(),
                    c.tool.is_some()
                        && c.tool == Some(cur)
                        && (self.active_custom.is_none()
                            || (on_pen && matches!(cur, Sel::Pen(_)) && self.pen.tab == 2)),
                ),
                (None, Some(k)) => {
                    let ct = &self.custom_tools[k];
                    (
                        ct.display_name().into(),
                        ct.note.clone(),
                        Some(match ct.role {
                            Some(ToolRole::SelectionPen { eraser: true }) => Icon::GSelEraser,
                            Some(ToolRole::SelectionPen { eraser: false }) => Icon::GSelPen,
                            Some(ToolRole::Bucket(_)) => Icon::GBucket,
                            Some(ToolRole::Gradient(_)) => Icon::GGradient,
                            None => kind_icon(ct.params.tool),
                        }),
                        matches!(ct.role, Some(ToolRole::SelectionPen { .. })),
                        true,
                        self.active_custom == Some(k),
                    )
                }
                (None, None) => {
                    paint::fill(&clip, rect, Color32::from_gray(0xf0));
                    continue;
                }
            };
            if selected {
                paint::fill(&clip, rect, t::SEL_EDGE);
                paint::fill(&clip, rect.shrink(1.0), t::SEL_INNER);
                paint::fill(&clip, rect.shrink(2.0), t::SEL_FILL);
            } else {
                paint::fill(&clip, rect, Color32::WHITE);
            }
            let color = match (blue, enabled) {
                (true, _) => Color32::from_rgb(0x80, 0x80, 0xff),
                (false, true) => t::TEXT,
                (false, false) => t::TEXT_DISABLED,
            };
            let name_clip = clip.with_clip_rect(rect.intersect(area));
            paint::text_at(
                &name_clip,
                rect.min.x + (3.0 * s).round(),
                rect.min.y + (9.0 * s).round(),
                &name,
                m.font_small,
                color,
            );
            if !note.is_empty() {
                paint::text_at(
                    &name_clip,
                    rect.min.x + (3.0 * s).round(),
                    rect.min.y + (20.0 * s).round(),
                    &note,
                    m.font_small,
                    Color32::from_gray(0x80),
                );
            }
            if let Some(icon) = icon {
                let isz = icons.size(icon);
                let at = pos2(rect.max.x - 3.0 - isz.x, rect.max.y - 3.0 - isz.y);
                let tint = if enabled {
                    Color32::WHITE
                } else {
                    Color32::from_white_alpha(80)
                };
                icons.draw(&name_clip, icon, at, tint);
            }
        }
        self.tool_grid_menu(ui.ctx(), &base, sets);
    }

    pub(crate) fn link_custom_to_set(&mut self, index: usize, set: usize) {
        let base = Self::grid_base(self.custom_tools[index].category(), set);
        let occupied: Vec<_> = base
            .iter()
            .enumerate()
            .filter_map(|(i, cell)| (!cell.name.is_empty()).then_some(i))
            .collect();
        self.duplicate_custom_cell(index, set, &occupied, true);
    }

    /// The tool cells' right-click menu (SAI's: 取消, 复制, 删除, 初始化设置,
    /// 属性). On an empty shape-layer cell it also offers SAI's 新建工具
    /// (NewTool_Caption) with the shape layer's tool types.
    fn tool_grid_menu(&mut self, ctx: &egui::Context, base: &[Cell], sets: &[String]) {
        let Some(i) = self.tool_ui.context_cell else {
            return;
        };
        let category = self.grid_category();
        let on_pen = category != ToolCategory::Raster;
        let set = self.grid_set();
        let base_kind = base.get(i).and_then(|c| match c.tool {
            Some(Sel::Brush(k)) => Some(k),
            _ => None,
        });
        let selection = base.get(i).and_then(|c| match c.tool {
            Some(Sel::Pen(eraser)) => Some(eraser),
            _ => None,
        });
        let base_pen = base.get(i).and_then(|c| match c.tool {
            Some(Sel::Line(tool, mode)) => Some(PenKind { tool, mode }),
            _ => None,
        });
        let free_in_base = base
            .get(i)
            .is_none_or(|b| b.name.is_empty() || matches!(b.tool, Some(Sel::Preset(..))));
        let custom = self
            .custom_tools
            .iter()
            .position(|c| free_in_base && c.category() == category && c.set == set && c.cell == i);
        let is_brush = base_kind.is_some() || base_pen.is_some() || custom.is_some();
        let empty = free_in_base && custom.is_none();
        let mut entries = vec![
            Entry::item(tr("取消(&X)"), "", true, GridAction::None),
            Entry::Sep,
        ];
        if category == ToolCategory::Shape {
            let can_add = i < 4096 && self.custom_tools.len() < 4096;
            entries.push(new_tool_entry(empty && can_add));
        }
        entries.extend([
            Entry::Sep,
            Entry::item(tr("复制(&C)"), "", is_brush, GridAction::Copy),
            Entry::Sub {
                label: tr("创建链接到工具组").into(),
                enabled: custom.is_some(),
                entries: sets
                    .iter()
                    .enumerate()
                    .map(|(index, name)| Entry::item(name, "", true, GridAction::Link(index)))
                    .collect(),
            },
            Entry::item(
                tr("删除(&D)"),
                "",
                custom.is_some()
                    && (on_pen || sumi_core::presets::builtin_preset(set, i).is_none()),
                GridAction::Delete,
            ),
            Entry::Sep,
            Entry::item(tr("初始化设置(&I)"), "", is_brush, GridAction::Reset),
            Entry::Sep,
            Entry::item(
                tr("属性(&R)"),
                "",
                is_brush || selection.is_some(),
                GridAction::Props,
            ),
        ]);
        let m = self.metrics;
        let Some(act) = crate::ui::menu::context(ctx, entries, &mut self.tool_ui.context, &m)
        else {
            if !self.tool_ui.context.is_open() {
                self.tool_ui.context_cell = None;
            }
            return;
        };
        self.tool_ui.context_cell = None;
        let used: Vec<usize> = base
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.name.is_empty())
            .map(|(k, _)| k)
            .collect();
        match act {
            GridAction::None => {}
            GridAction::New(tool) => {
                let name = CustomTool::SHAPE_TOOLS
                    .iter()
                    .find(|(t, _)| *t == tool)
                    .map_or("", |(_, n)| tr(n));
                self.new_custom_tool(
                    PenState::default().brushes[tool.slot()].clone(),
                    name,
                    0,
                    i,
                    Some(PenKind {
                        tool,
                        mode: PenMode::Basic,
                    }),
                    true,
                );
            }
            GridAction::Link(destination) => {
                if let Some(k) = custom {
                    self.link_custom_to_set(k, destination);
                }
            }
            GridAction::Copy => {
                if let Some(k) = custom {
                    self.duplicate_custom_cell(k, set, &used, false);
                    return;
                }
                let (params, name, pen) = match (base_kind, base_pen) {
                    (Some(kind), _) => (
                        self.brushes[ToolKind::ALL.iter().position(|t| *t == kind).unwrap_or(0)]
                            .clone(),
                        base[i].name.to_string(),
                        None,
                    ),
                    (None, Some(k)) => (
                        self.pen.brushes[k.tool.slot()].clone(),
                        base[i].name.to_string(),
                        Some(k),
                    ),
                    _ => return,
                };
                self.copy_tool(params, &name, set, &used, pen);
            }
            GridAction::Delete => {
                if let Some(k) = custom {
                    self.delete_custom(k);
                }
            }
            GridAction::Reset => match (custom, base_kind, base_pen) {
                (Some(k), _, _) => {
                    let owner = k;
                    let k = self.source_index(k);
                    self.custom_tools[k].params = match self.custom_tools[k].pen {
                        Some(p) => PenState::default().brushes[p.tool.slot()].clone(),
                        None => sumi_core::presets::builtin_preset(
                            self.custom_tools[k].set,
                            self.custom_tools[k].cell,
                        )
                        .map_or_else(
                            || self.custom_tools[k].params.tool.basic_preset(),
                            |p| p.params(),
                        ),
                    };
                    match &mut self.custom_tools[k].role {
                        Some(ToolRole::Bucket(b)) => {
                            let w = crate::selecting::WandSettings::default();
                            b.tolerance = w.tolerance;
                            b.gap = w.gap;
                            b.expand = w.expand;
                            b.mode = w.mode;
                            b.merged = w.merged;
                            b.marked = w.marked;
                            b.omissions = w.omissions;
                            b.antialias = w.antialias;
                            b.ignore_existing = w.ignore_existing;
                        }
                        Some(ToolRole::Gradient(g)) => *g = Default::default(),
                        _ => {}
                    }
                    if self.active_source() == Some(k) {
                        self.select_custom(self.active_custom.unwrap_or(owner));
                    }
                }
                (None, Some(kind), _) => *self.brush_for_mut(kind) = kind.basic_preset(),
                (None, None, Some(p)) => {
                    self.pen.brushes[p.tool.slot()] =
                        PenState::default().brushes[p.tool.slot()].clone();
                }
                _ => {}
            },
            GridAction::Props => {
                match (custom, base_kind, base_pen) {
                    (Some(k), _, _) => self.select_custom(k),
                    (None, Some(kind), _) => self.set_brush_tool(kind),
                    (None, None, Some(p)) => self.select_pen_tool(p.tool, p.mode),
                    _ => match selection {
                        Some(eraser) => self.select(Sel::Pen(eraser)),
                        None => return,
                    },
                }
                let label = base.get(i).map_or("", |cell| cell.name);
                self.open_tool_properties(label);
            }
        }
    }
}

#[derive(Clone, PartialEq)]
enum GridAction {
    None,
    New(PenTool),
    Copy,
    Link(usize),
    Delete,
    Reset,
    Props,
}

/// The shape panel's 新建工具 submenu, enabled on an empty cell.
fn new_tool_entry(enabled: bool) -> Entry<GridAction> {
    Entry::Sub {
        label: tr("新建工具").into(),
        enabled,
        entries: CustomTool::SHAPE_TOOLS
            .iter()
            .map(|&(tool, name)| Entry::item(tr(name), "", true, GridAction::New(tool)))
            .chain([Entry::item(tr("更改形状"), "", false, GridAction::None)])
            .collect(),
    }
}

/// The grid icon of a brush kind.
fn kind_icon(k: ToolKind) -> Icon {
    match k {
        ToolKind::Pencil => Icon::GPencil,
        ToolKind::Airbrush => Icon::GAirbrush,
        ToolKind::Brush => Icon::GBrush,
        ToolKind::Watercolor => Icon::GWater,
        ToolKind::Marker => Icon::GMarker,
        ToolKind::Eraser => Icon::GEraser,
        ToolKind::Blur => Icon::GBlur,
        ToolKind::Smudge => Icon::ToolHand,
        ToolKind::Binary | ToolKind::PixelPen => Icon::GPencil,
        ToolKind::BinaryEraser => Icon::GEraser,
        ToolKind::Scatter => Icon::GScatter,
        ToolKind::EffectPen => Icon::GFx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_shape_tool_submenu_lists_the_shape_tools() {
        for enabled in [true, false] {
            let Entry::Sub {
                enabled: e,
                entries,
                ..
            } = new_tool_entry(enabled)
            else {
                panic!("新建工具 is a submenu");
            };
            assert_eq!(e, enabled);
            assert!(entries.iter().any(|entry| matches!(
                entry,
                Entry::Item {
                    action: GridAction::New(PenTool::Pen),
                    ..
                }
            )));
        }
    }
}
