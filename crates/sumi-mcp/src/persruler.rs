use crate::{
    SumiServer,
    args::*,
    response::{ToolResult, ok_json, tool_error},
};
use serde_json::json;
use sumi_core::{Command, Outcome, persruler::PerspectiveRuler};

impl PerspectiveRulerOptions {
    fn apply(
        self,
        mut r: PerspectiveRuler,
        movement: Option<[f64; 2]>,
    ) -> Result<PerspectiveRuler, &'static str> {
        if let Some(angle) = self.angle {
            r.angle = angle;
        }
        if let Some(origin) = self.origin {
            r.offset = origin;
        }
        if let Some(p) = self.controls {
            r.controls = p.map(|p| r.to_local(p));
        }
        if let Some(d) = self.detect {
            if d > 7 {
                return Err("detect must be a mask in 0..=7");
            }
            r.detect = [d, 0];
        }
        if let Some(fixed) = self.fixed {
            if fixed
                .iter()
                .enumerate()
                .any(|(i, b)| *b && !r.lock_available(i))
            {
                return Err("the requested VP lock is unavailable for this ruler");
            }
            r.fixed = fixed;
        }
        if let Some(delta) = movement {
            r = r.translated(delta, false);
        }
        if !r.is_valid() {
            return Err("perspective rulers require 1..=3 points and finite geometry");
        }
        Ok(r)
    }
}

impl SumiServer {
    pub(super) fn add_ruler_impl(&self, a: AddPerspectiveRulerArgs) -> ToolResult {
        let mut ed = self.lock();
        let doc = ed.document();
        let r = PerspectiveRuler::for_canvas(a.points, doc.width, doc.height);
        let r = match a.options.apply(r, None) {
            Ok(r) => r,
            Err(e) => return tool_error(e),
        };
        match ed.apply(Command::AddPerspectiveRulerLayer {
            name: a.name,
            above: a.above,
            parent: a.parent,
            points: a.points,
            ruler: Some(Box::new(r)),
        }) {
            Ok(Outcome::LayerAdded { layer }) => ok_json(json!({"layer":layer})),
            Ok(_) => tool_error("no perspective ruler layer created"),
            Err(e) => tool_error(e),
        }
    }
    pub(super) fn set_ruler_impl(&self, a: SetPerspectiveRulerArgs) -> ToolResult {
        let mut ed = self.lock();
        let r = match ed.document().layer(a.layer) {
            Ok(l) => match l.pers.as_deref() {
                Some(r) => r.clone(),
                None => return tool_error("layer is not an editable perspective ruler"),
            },
            Err(e) => return tool_error(e),
        };
        let r = if a.reset {
            let mut next =
                PerspectiveRuler::for_canvas(r.points, ed.document().width, ed.document().height);
            next.extra = r.extra;
            next
        } else {
            r
        };
        let ruler = match a.options.apply(r, a.r#move) {
            Ok(r) => r,
            Err(e) => return tool_error(e),
        };
        match ed.apply(Command::SetPerspectiveRuler {
            layer: a.layer,
            ruler,
        }) {
            Ok(out) => ok_json(json!(out)),
            Err(e) => tool_error(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tools_share_ruler_state_with_document_info_and_undo() {
        let server = SumiServer::default();
        let result = server
            .add_ruler_impl(
                serde_json::from_value(json!({"points":2,"name":"guide","origin":[7.5,9.5]}))
                    .unwrap(),
            )
            .unwrap();
        assert_ne!(result.is_error, Some(true));
        let info = SumiServer::info_json(&server.lock());
        let layer = info["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["name"] == "guide")
            .unwrap();
        assert_eq!(layer["pers"]["points"], 2);
        assert_eq!(layer["pers"]["origin"], json!([7.5, 9.5]));
        let id = layer["id"].clone();
        let args = serde_json::from_value(
            json!({"layer":id,"detect":4,"fixed":[true,false,false],"move":[12,-2]}),
        )
        .unwrap();
        assert_ne!(server.set_ruler_impl(args).unwrap().is_error, Some(true));
        let mut ed = server.lock();
        let r = ed
            .document()
            .layer(id.as_u64().unwrap() as u32)
            .unwrap()
            .pers
            .as_ref()
            .unwrap();
        assert_eq!(r.detect, [4, 0]);
        assert_eq!(r.offset, [19.5, 7.5]);
        assert!(r.fixed[0]);
        ed.undo().unwrap();
        assert_eq!(SumiServer::info_json(&ed)["layers"], info["layers"]);
    }
}
