use crate::{
    SumiServer,
    args::{AddSymmetryRulerArgs, SetSymmetryRulerArgs, SymmetryRulerOptions},
    response::{ToolResult, ok_json, tool_error},
};
use serde_json::json;
use sumi_core::{Command, Outcome, symmruler::SymmetryRuler};

impl SymmetryRulerOptions {
    fn apply(self, mut r: SymmetryRuler) -> Result<SymmetryRuler, &'static str> {
        if let Some(center) = self.center {
            r.center = center;
        }
        if let Some(angle) = self.angle {
            r.angle = angle;
        }
        if let Some(divisions) = self.divisions {
            r.divisions = divisions;
        }
        if let Some(mirror) = self.mirror {
            r.mirror = mirror;
        }
        if let Some(pixel_boundary) = self.pixel_boundary {
            r.pixel_boundary = pixel_boundary;
        }
        if r.is_valid() {
            Ok(r)
        } else {
            Err("symmetry rulers require finite geometry and 1..=20 divisions")
        }
    }
}

impl SumiServer {
    pub(super) fn add_symmetry_ruler_impl(&self, a: AddSymmetryRulerArgs) -> ToolResult {
        let mut ed = self.lock();
        let doc = ed.document();
        let center = [f64::from(doc.width) * 0.5, f64::from(doc.height) * 0.5];
        let ruler = match a.options.apply(SymmetryRuler::new(center)) {
            Ok(r) => r,
            Err(e) => return tool_error(e),
        };
        match ed.apply(Command::AddSymmetryRulerLayer {
            name: a.name,
            parent: a.parent,
            above: a.above,
            ruler: Some(Box::new(ruler)),
        }) {
            Ok(Outcome::LayerAdded { layer }) => ok_json(json!({ "layer": layer })),
            Ok(_) => tool_error("no symmetry ruler layer created"),
            Err(e) => tool_error(e),
        }
    }

    pub(super) fn set_symmetry_ruler_impl(&self, a: SetSymmetryRulerArgs) -> ToolResult {
        let mut ed = self.lock();
        let layer = match ed.document().layer(a.layer) {
            Ok(l) => l,
            Err(e) => return tool_error(e),
        };
        let Some(r) = layer.symm.as_deref() else {
            return tool_error("layer is not an editable symmetry ruler");
        };
        let ruler = match a.options.apply(r.clone()) {
            Ok(r) => r,
            Err(e) => return tool_error(e),
        };
        match ed.apply(Command::SetSymmetryRuler {
            layer: a.layer,
            ruler,
        }) {
            Ok(out) => ok_json(json!(out)),
            Err(e) => tool_error(e),
        }
    }
}
