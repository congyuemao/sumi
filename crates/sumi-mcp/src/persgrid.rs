//! Perspective guide tools share the core validation and command journal.
use serde_json::json;
use sumi_core::{Command, Outcome, persgrid::PerspectiveGrid};

use crate::{
    SumiServer,
    args::*,
    response::{ToolResult, ok_json, tool_error},
};

fn update(
    mut grid: PerspectiveGrid,
    corners: Option<[[f64; 2]; 4]>,
    divisions: Option<[u32; 3]>,
    snap: Option<GridSnap>,
    movement: Option<[f64; 2]>,
) -> Result<PerspectiveGrid, &'static str> {
    // Replace all four corners together: intermediate one-corner edits need
    // not be convex even when both the old and requested footprints are valid.
    if let Some(corners) = corners {
        grid.corners = corners.map(|p| grid.to_local(p));
    }
    if let Some(divisions) = divisions {
        grid.divisions = divisions;
    }
    if let Some(snap) = snap {
        grid.snap = [
            match snap {
                GridSnap::None => 0,
                GridSnap::Lines => 1,
                GridSnap::Knots => 2,
            },
            0,
        ];
    }
    if let Some([dx, dy]) = movement {
        grid.offset[0] += dx;
        grid.offset[1] += dy;
    }
    if grid.is_valid() {
        Ok(grid)
    } else {
        Err(
            "invalid perspective grid: use 2 or 3 points, finite coordinates, convex nondegenerate corners and divisions in 1..=100",
        )
    }
}

fn edit(
    mut grid: PerspectiveGrid,
    a: SetPerspectiveGridArgs,
) -> Result<PerspectiveGrid, &'static str> {
    if a.red.is_some() || a.depth_ratio.is_some() || a.depth_distance.is_some() {
        if grid.points != 3 {
            return Err("red and depth require a three-point grid");
        }
        if let Some(red) = a.red {
            grid.red = grid.to_local(red);
            grid.red_finite = true;
        }
        if let Some(ratio) = a.depth_ratio {
            if !(-10.0..=0.95).contains(&ratio) {
                return Err("depth_ratio must be in -10..=0.95");
            }
            grid.depth_ratio = ratio;
        }
        if let Some(distance) = a.depth_distance {
            grid.depth_distance = distance;
        }
    }
    if let Some(fixed) = a.fixed {
        grid.fixed = fixed;
    }
    let grid = update(grid, a.corners, a.divisions, a.snap, a.r#move)?;
    if let Some(selection) = a.surface {
        grid.with_surface(selection)
            .ok_or("invalid surface selection or degenerate face")
    } else {
        grid.edit_valid()
            .then_some(grid)
            .ok_or("invalid opposite face")
    }
}

impl SumiServer {
    pub(super) fn add_grid_impl(&self, a: AddPerspectiveGridArgs) -> ToolResult {
        let mut ed = self.lock();
        let doc = ed.document();
        let grid = match update(
            PerspectiveGrid::for_canvas(a.points, doc.width, doc.height),
            a.corners,
            a.divisions,
            a.snap,
            None,
        ) {
            Ok(g) => g,
            Err(e) => return tool_error(e),
        };
        match ed.apply(Command::AddGridLayer {
            name: a.name,
            above: a.above,
            parent: a.parent,
            points: a.points,
            grid: Some(Box::new(grid)),
        }) {
            Ok(Outcome::LayerAdded { layer }) => ok_json(json!({ "layer": layer })),
            Ok(_) => tool_error("perspective grid creation returned no layer"),
            Err(e) => tool_error(e),
        }
    }

    pub(super) fn set_grid_impl(&self, a: SetPerspectiveGridArgs) -> ToolResult {
        let mut ed = self.lock();
        let grid = match ed.document().layer(a.layer) {
            Ok(l) => match &l.grid {
                Some(g) => g.as_ref().clone(),
                None => return tool_error("layer is not an editable perspective grid"),
            },
            Err(e) => return tool_error(e),
        };
        let grid = if let Some(plane) = a.ruler_plane {
            let Some(next) = ed
                .document()
                .active_perspective_ruler()
                .and_then(|l| l.pers.as_ref())
                .and_then(|r| grid.on_ruler_plane(r, plane))
            else {
                return tool_error("no usable multi-point ruler or invalid plane");
            };
            next
        } else {
            grid
        };
        let layer = a.layer;
        let grid = match edit(grid, a) {
            Ok(g) => g,
            Err(e) => return tool_error(e),
        };
        match ed.apply(Command::SetGrid { layer, grid }) {
            Ok(outcome) => ok_json(json!(outcome)),
            Err(e) => tool_error(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn red_depth_surface_and_lock_are_one_edit() {
        let args = |v| serde_json::from_value(v).unwrap();
        let mut g = PerspectiveGrid::square(3, [0.; 2], 20.);
        g.offset = [20., 30.];
        let next = edit(
            g.clone(),
            args(json!({"layer":1,"red":[120,80],"depth_ratio":0.25,
            "depth_distance":36.0,"fixed":true,"move":[5,0]})),
        )
        .unwrap();
        assert_eq!(next.to_canvas(next.red), [125., 80.]);
        assert_eq!(
            (next.depth_ratio, next.depth_distance, next.fixed),
            (0.25, 36., true)
        );
        assert_eq!(
            edit(next.clone(), args(json!({"layer":1,"surface":1}))).unwrap(),
            next.with_surface(1).unwrap()
        );
        assert!(edit(g.clone(), args(json!({"layer":1,"surface":6}))).is_err());
        assert!(edit(g, args(json!({"layer":1,"depth_ratio":1.0}))).is_err());
    }
}
