//! Grid warp construction and application.

use serde_json::json;
use sumi_core::Command;
use sumi_core::gridwarp::GridWarp;

use crate::response::{ToolResult, ok_json, tool_error};
use crate::selection::{default_area, selection_json};
use crate::{GridWarpArgs, SumiServer};

impl SumiServer {
    pub(super) fn grid_warp_layer_impl(&self, a: GridWarpArgs) -> ToolResult {
        if !(1..=32).contains(&a.cols) || !(1..=32).contains(&a.rows) {
            return tool_error("cols and rows must be 1..=32");
        }
        let mut ed = self.lock();
        let src = match a.source_rect {
            Some(r) => r,
            None => match default_area(ed.document(), a.layer) {
                Ok(Some(r)) => r,
                Ok(None) => {
                    return tool_error(
                        "the layer is empty and nothing is selected: nothing to warp",
                    );
                }
                Err(e) => return tool_error(e),
            },
        };
        let mut grid = GridWarp::new(src, a.cols, a.rows, a.kind);
        grid.blend = a.blend;
        for n in &a.nodes {
            if n.col > a.cols || n.row > a.rows {
                return tool_error(format!(
                    "node ({}, {}) is outside the {}x{} grid (col 0..={}, row 0..={})",
                    n.col, n.row, a.cols, a.rows, a.cols, a.rows
                ));
            }
            let p = &mut grid.points[n.row * (a.cols + 1) + n.col];
            p[0] += n.dx;
            p[1] += n.dy;
        }
        let cmd = Command::GridWarpLayer {
            layer: a.layer,
            grid,
            mode: a.mode,
        };
        match ed.apply(cmd) {
            Ok(_) => ok_json(json!({ "ok": true, "selection": selection_json(ed.document()) })),
            Err(e) => tool_error(e),
        }
    }
}
