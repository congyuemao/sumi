//! Shared conversion for the Tools menu and the reviewed migration plan.
use super::{App, tools_store::CustomTool};
use crate::i18n::trf;
use sumi_core::saitool;

#[derive(Default)]
pub(super) struct ImportedTools {
    pub(super) added: usize,
    pub(super) skipped: Vec<String>,
    same: usize,
    /// One entry per source cell in folder order, including skipped tools.
    pub(super) uids: Vec<Option<u64>>,
}

impl App {
    pub(super) fn append_sai_tools(
        &mut self,
        folder: &saitool::ToolFolder,
    ) -> (usize, Vec<String>, usize) {
        let imported = self.import_sai_tools_with_uids(folder);
        (imported.added, imported.skipped, imported.same)
    }

    pub(super) fn import_sai_tools_with_uids(
        &mut self,
        folder: &saitool::ToolFolder,
    ) -> ImportedTools {
        let mut result = ImportedTools::default();
        for group in &folder.groups {
            let tools: Vec<_> = group
                .tools
                .iter()
                .map(|(cell, tool)| import_settings(*cell, tool))
                .collect();
            if let Some(uids) =
                matched_group(&self.custom_tools, &self.extra_sets, &group.name, &tools)
            {
                result.same += uids.iter().flatten().count();
                result.uids.extend(uids);
                continue;
            }
            let set = 4 + self.extra_sets.len();
            let mut any = false;
            for ((_, source), tool) in group.tools.iter().zip(tools) {
                let Some(mut tool) = tool else {
                    result.skipped.push(trf(
                        "{name}（{id}）",
                        &[("name", &source.name), ("id", &source.tid)],
                    ));
                    result.uids.push(None);
                    continue;
                };
                if tool.pen.is_some() {
                    let Some(cell) = self.free_linework_cell(tool.set) else {
                        result
                            .skipped
                            .push(trf("{name}（钢笔工具组已满）", &[("name", &source.name)]));
                        result.uids.push(None);
                        continue;
                    };
                    tool.cell = cell;
                } else {
                    tool.set = set;
                    any = true;
                }
                tool.uid = self.next_custom_uid();
                result.uids.push(Some(tool.uid));
                self.custom_tools.push(tool);
                result.added += 1;
            }
            if any {
                self.extra_sets.push(group.name.clone());
            }
        }
        result
    }
}

fn import_settings(cell: usize, tool: &saitool::SaiTool) -> Option<CustomTool> {
    let (params, pen, role) = converted_tool(tool)?;
    Some(CustomTool {
        uid: 0,
        link: None,
        smoothing: saitool::smoothing_index(tool),
        pen,
        shape: false,
        role,
        name: super::dialogs::fit_tool_name(&tool.name),
        note: tool.values.get("desc").cloned().unwrap_or_default(),
        params,
        set: pen.map_or(0, |p| p.mode as usize),
        cell,
        recorded: None,
    })
}

fn matched_group(
    existing: &[CustomTool],
    sets: &[String],
    name: &str,
    tools: &[Option<CustomTool>],
) -> Option<Vec<Option<u64>>> {
    let mut imported = tools.iter().flatten().peekable();
    imported.peek()?;
    let find = |set: Option<usize>| {
        let mut used = std::collections::HashSet::new();
        let mut uids = Vec::with_capacity(tools.len());
        for tool in tools {
            let Some(tool) = tool else {
                uids.push(None);
                continue;
            };
            let dst = existing.iter().find(|c| {
                (if tool.pen.is_some() {
                    c.set == tool.set
                } else {
                    Some(c.set) == set && c.cell == tool.cell
                }) && c.pen == tool.pen
                    && c.shape == tool.shape
                    && c.role == tool.role
                    && c.name == tool.name
                    && c.note == tool.note
                    && c.smoothing == tool.smoothing
                    && c.link == tool.link
                    && c.recorded == tool.recorded
                    && c.params == tool.params
                    && !used.contains(&c.uid)
            })?;
            used.insert(dst.uid);
            uids.push(Some(dst.uid));
        }
        Some(uids)
    };
    if imported.all(|tool| tool.pen.is_some()) {
        find(None)
    } else {
        sets.iter()
            .enumerate()
            .filter(|(_, n)| *n == name)
            .find_map(|(i, _)| find(Some(4 + i)))
    }
}

pub(super) fn converted_tool(
    tool: &saitool::SaiTool,
) -> Option<(
    sumi_core::BrushParams,
    Option<super::pen::PenKind>,
    Option<super::tools_store::ToolRole>,
)> {
    use super::pen::{PenKind, PenMode, PenTool};
    use super::tools_store::ToolRole;
    let role = if matches!(
        tool.tid.as_str(),
        "selpen" | "selers" | "bselpen" | "bselers"
    ) {
        Some(ToolRole::SelectionPen {
            eraser: tool.tid.ends_with("ers"),
        })
    } else if let Some(bucket) = saitool::to_bucket(tool) {
        Some(ToolRole::Bucket(bucket))
    } else {
        saitool::to_gradient(tool).map(ToolRole::Gradient)
    };
    let line = saitool::to_freehand_pen(tool);
    let pen = line.as_ref().map(|_| PenKind {
        tool: PenTool::Pen,
        mode: if tool.xid == "v1inkpen" {
            PenMode::Ver1
        } else if tool.tid == "binkpen" {
            PenMode::Binary
        } else {
            PenMode::Basic
        },
    });
    let params = line
        .or_else(|| saitool::to_brush(tool))
        .or_else(|| saitool::to_selection_pen(tool))
        .or_else(|| role.map(|_| sumi_core::ToolKind::Pencil.basic_preset()))?;
    Some((params, pen, role))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_group_maps_source_cells_to_existing_uids_in_order() {
        let pen = saitool::parse_tool("tidstr=S:pencil\nname=U:Pen").unwrap();
        let tools = [import_settings(3, &pen), None, import_settings(7, &pen)];
        let existing: Vec<_> = tools
            .iter()
            .flatten()
            .rev()
            .cloned()
            .map(|mut c| {
                c.uid = 100 + c.cell as u64;
                c.set = 4;
                c
            })
            .collect();
        assert_eq!(
            matched_group(&existing, &["Set".into()], "Set", &tools),
            Some(vec![Some(103), None, Some(107)])
        );
    }

    #[test]
    fn changed_import_settings_create_a_new_group() {
        let group = |settings: &str| {
            let tool =
                saitool::parse_tool(&format!("tidstr=S:bucket\nname=U:Fill\n{settings}")).unwrap();
            [import_settings(0, &tool)]
        };
        let original = group("tabflt=I:1\nextmode=I:1\ndesc=U:old");
        let mut dest = original[0].clone().unwrap();
        dest.set = 4;
        dest.uid = 7;
        let existing = [dest];
        let find =
            |tools: &[Option<CustomTool>]| matched_group(&existing, &["Set".into()], "Set", tools);
        assert_eq!(find(&original), Some(vec![Some(7)]));
        for change in [
            "tabflt=I:2\nextmode=I:1\ndesc=U:old",
            "tabflt=I:1\nextmode=I:2\ndesc=U:old",
            "tabflt=I:1\nextmode=I:1\ndesc=U:new",
        ] {
            assert_eq!(find(&group(change)), None);
        }
    }
}
