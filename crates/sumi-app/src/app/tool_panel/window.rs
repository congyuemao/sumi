//! Inventory the same cells and settings used by the panel, including linked copies.
use super::{
    App, CanvasTool, FIXED_TOOLS, Sel,
    cells::{pen_set, shape_set, tool_set},
    group_names,
};
use crate::app::tools_store::{ToolCategory, ToolRole};
use crate::i18n::tr;
use sumi_mcp::window::WindowTool;

fn kind(sel: Sel) -> String {
    let value = match sel {
        Sel::Brush(t) => serde_json::json!(t),
        Sel::Canvas(t) => serde_json::json!(t),
        Sel::Line(t, _) => serde_json::json!(t),
        Sel::Pen(true) => return "selection_eraser".into(),
        Sel::Pen(false) => return "selection_pen".into(),
        Sel::Preset(..) => unreachable!("factory preset cells use their custom tool settings"),
    };
    value
        .as_str()
        .expect("tool enum serializes as a name")
        .into()
}

impl App {
    pub(in crate::app) fn window_tools(&self) -> Vec<WindowTool> {
        let selected = self.current_sel();
        let active_panel = if self.shape_layer() {
            "shape"
        } else if self.pen_layer().is_some() {
            "pen"
        } else {
            "raster"
        };
        let active_set = if active_panel == "pen" {
            self.pen.tab
        } else if active_panel == "shape" {
            0
        } else {
            self.tool_ui.set
        };
        let mut cells = Vec::new();
        let mut current = None;
        // A selected custom cell wins; a built-in can occur on several tabs.
        // Prefer its visible tab, then another tab of the same layer type.
        let mut best = 0;
        let mut push = |tool: WindowTool, sel, rank| {
            if rank > best && sel == selected {
                best = rank;
                current = Some(cells.len());
            }
            cells.push(tool);
        };
        for (i, (_, sel)) in FIXED_TOOLS.iter().enumerate() {
            if let Some(Sel::Canvas(t)) = *sel {
                push(
                    WindowTool {
                        uid: -1 - i as i128,
                        panel: "fixed",
                        group: tr("固定工具").into(),
                        set: None,
                        cell: i,
                        name: t.name().into(),
                        custom: false,
                        current: false,
                        kind: kind(Sel::Canvas(t)),
                        brush: Self::brush_with_background(self.brush(), self.bg_color),
                    },
                    Sel::Canvas(t),
                    2,
                );
            }
        }
        for (p, panel) in ["raster", "pen", "shape"].into_iter().enumerate() {
            let groups = group_names(panel == "shape", panel == "pen", &self.extra_sets);
            for (set, group) in groups.iter().enumerate() {
                let base = match panel {
                    "pen" => pen_set(set),
                    "shape" => shape_set(),
                    _ => tool_set(set),
                };
                for (cell, b) in base.iter().enumerate() {
                    let Some(sel) = b.tool else { continue };
                    let brush = match sel {
                        Sel::Brush(k) => &self.brushes[Self::tool_index(k)],
                        Sel::Pen(e) if panel == "pen" && set == 2 => self
                            .ver1_selection_tool(e)
                            .map(|i| &self.custom_tools[self.source_index(i)].params)
                            .unwrap_or(&self.sel_brushes[usize::from(e)]),
                        Sel::Pen(e) => &self.sel_brushes[usize::from(e)],
                        Sel::Line(t, _) => &self.pen.brushes[t.slot()],
                        Sel::Canvas(_) => self.brush(),
                        Sel::Preset(..) => continue,
                    };
                    // Built-ins have negative IDs, disjoint from every persisted custom u64.
                    let uid = -1 - (((p + 1) * 4 + set) * 4096 + cell) as i128;
                    let rank = if panel == active_panel {
                        3 + usize::from(set == active_set)
                    } else {
                        1
                    };
                    push(
                        WindowTool {
                            uid,
                            panel,
                            group: group.clone(),
                            set: Some(set),
                            cell,
                            name: b.name.into(),
                            custom: false,
                            current: false,
                            kind: kind(sel),
                            brush: Self::brush_with_background(brush, self.bg_color),
                        },
                        sel,
                        rank,
                    );
                }
            }
            let category = match panel {
                "pen" => ToolCategory::Pen,
                "shape" => ToolCategory::Shape,
                _ => ToolCategory::Raster,
            };
            for (i, c) in self
                .custom_tools
                .iter()
                .enumerate()
                .filter(|(_, c)| c.category() == category)
            {
                let source = &self.custom_tools[self.source_index(i)];
                let sel = if let Some(p) = source.pen {
                    Sel::Line(p.tool, p.mode)
                } else {
                    match source.role {
                        Some(ToolRole::Bucket(_)) => Sel::Canvas(CanvasTool::Bucket),
                        Some(ToolRole::Gradient(_)) => Sel::Canvas(CanvasTool::Gradient),
                        Some(ToolRole::SelectionPen { eraser }) => Sel::Pen(eraser),
                        None => Sel::Brush(source.params.tool),
                    }
                };
                let rank = if self.active_custom == Some(i) && panel == active_panel {
                    5
                } else {
                    0
                };
                push(
                    WindowTool {
                        uid: c.uid.into(),
                        panel,
                        group: groups.get(c.set).cloned().unwrap_or_default(),
                        set: Some(c.set),
                        cell: c.cell,
                        name: c.name.clone(),
                        custom: true,
                        current: false,
                        kind: kind(sel),
                        brush: Self::brush_with_background(&source.params, self.bg_color),
                    },
                    sel,
                    rank,
                );
            }
        }
        if let Some(i) = current {
            cells[i].current = true;
            cells[i].brush = Self::brush_with_background(self.brush(), self.bg_color);
        }
        cells
    }
}
