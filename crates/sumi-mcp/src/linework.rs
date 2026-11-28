//! Editable pen path command conversion.

use sumi_core::Command;

use crate::response::{ToolResult, tool_error};
use crate::{EditPenArgs, SumiServer};

impl SumiServer {
    pub(super) fn edit_pen_paths_impl(&self, a: EditPenArgs) -> ToolResult {
        let cmd = match a.action.as_str() {
            "geometry" => {
                let Some(edit) = a.geometry else {
                    return tool_error("geometry action needs geometry");
                };
                Command::EditPenGeometry {
                    layer: a.layer,
                    edit,
                }
            }
            "delete" => Command::DeletePenPaths {
                layer: a.layer,
                paths: a.paths,
            },
            "style" => Command::SetPenStyle {
                layer: a.layer,
                paths: a.paths,
                color: a.color,
                size: a.size,
                density: a.density,
                hardness: a.hardness,
                binary: a.binary,
            },
            "move" => Command::MovePenPaths {
                layer: a.layer,
                paths: a.paths,
                dx: a.dx.unwrap_or(0.0),
                dy: a.dy.unwrap_or(0.0),
            },
            "erase" => {
                let Some(points) = a.points else {
                    return tool_error("erase needs points");
                };
                Command::ErasePenLayers {
                    scopes: a.erase_scopes,
                    layer: a.layer,
                    points,
                    radius: a.radius.unwrap_or(5.0),
                    extent: a.extent,
                }
            }
            "pressure" => {
                let ([path], Some(node), Some(edit)) = (a.paths.as_slice(), a.node, a.edit) else {
                    return tool_error("pressure needs exactly one path, node ID, and edit");
                };
                Command::EditPenPressure {
                    layer: a.layer,
                    changes: vec![sumi_core::linework::PressureChange {
                        path: *path,
                        node,
                        edit,
                    }],
                }
            }
            "set_nodes" => {
                let (Some(nodes), [path]) = (a.nodes, a.paths.as_slice()) else {
                    return tool_error("set_nodes needs exactly one path and nodes");
                };
                Command::SetPenPath {
                    layer: a.layer,
                    path: *path,
                    nodes,
                    closed: a.closed,
                }
            }
            other => {
                return tool_error(format!(
                    "unknown pen edit action {other:?}; expected delete, erase, style, move, geometry, pressure, or set_nodes"
                ));
            }
        };
        self.run(cmd)
    }
}
