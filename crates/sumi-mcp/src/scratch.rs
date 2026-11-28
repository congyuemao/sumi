//! The scratch pad (调色盘 in the window): a small separate canvas to try brushes
//! and mix colours on, then pick colours from. It is not part of the
//! document: nothing painted here shows in the picture, the layers or the
//! undo history.

use std::time::Instant;

use base64::Engine as _;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::json;
use sumi_core::{Color, Command, Document, Editor, Target, io};

use crate::SumiServer;
use crate::args::{ScratchPaintArgs, ScratchPickArgs};
use crate::preview::ms_since;
use crate::response::{ToolResult, ok_json, tool_error};

/// Default pad size.
const PAD_SIZE: [u32; 2] = [512, 320];

/// A new pad: one layer filled with `bg` (opaque, so mixing brushes pick
/// the pad colour up as they would paper) over no paper.
pub(crate) fn new_pad([w, h]: [u32; 2], bg: Color) -> Result<Editor, String> {
    if !(32..=1024).contains(&w) || !(32..=1024).contains(&h) {
        return Err(format!("size must be 32..=1024 each, got [{w}, {h}]"));
    }
    let doc = Document::new(w, h, None).map_err(|e| e.to_string())?;
    let layer = doc.layers[0].id;
    let mut ed = Editor::new(doc);
    // the pad keeps no history worth having
    ed.set_history_limit(1);
    ed.apply(Command::Fill {
        layer,
        color: bg,
        opacity: 1.0,
        target: Target::Pixels,
    })
    .map_err(|e| e.to_string())?;
    Ok(ed)
}

impl SumiServer {
    pub(crate) fn scratch_paint_impl(&self, a: ScratchPaintArgs) -> ToolResult {
        let mut pad = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        if self.attached && (a.clear || a.size.is_some() || a.background.is_some()) {
            return tool_error(
                "cannot clear or replace the user's scratch page; only paint on it (clear, size and background are unavailable)",
            );
        }
        if !self.attached && (a.clear || pad.is_none()) {
            let size = a.size.unwrap_or(PAD_SIZE);
            match new_pad(size, a.background.unwrap_or(Color::WHITE)) {
                Ok(ed) => *pad = Some(ed),
                Err(e) => return tool_error(e),
            }
        } else if a.size.is_some() || a.background.is_some() {
            return tool_error("size and background only apply with clear: true");
        }
        let Some(ed) = pad.as_mut() else {
            return tool_error("no scratch pad");
        };
        let layer = ed.document().layers[0].id;
        if self.attached {
            let mut main = self.lock();
            if let Some(mut execution) = main.take_execution() {
                execution.display_document(main.document().clone());
                ed.set_execution(Some(execution));
            }
        }
        ed.set_author(sumi_core::command::Author::Agent);
        let t = Instant::now();
        let n = a.strokes.len();
        let result = ed.apply_group(
            a.strokes.into_iter().map(|s| Command::Stroke {
                layer,
                brush: s.brush,
                points: s.points,
                target: Target::Pixels,
                symmetry: None,
            }),
            "scratch strokes",
            false,
        );
        ed.set_execution(None);
        if let Some((i, e)) = result.failed {
            return tool_error(format!(
                "stroke {i} of {n}: {e} (strokes before it stay on the pad)"
            ));
        }
        let execute_ms = ms_since(t);
        let doc = ed.document();
        let max = a.max_size.unwrap_or(512).clamp(16, 1024);
        match io::preview_png(doc, max) {
            Ok((png, w, h)) => {
                let info = json!({
                    "pad": [doc.width, doc.height],
                    "painted": result.outcomes.len(),
                    "stopped": result.cancelled,
                    "image": [w, h],
                    "scale": f64::from(w) / f64::from(doc.width),
                    "timing": { "execute_ms": execute_ms },
                    "note": "pad pixels = image pixels / scale; scratch_pick reads colours from the pad",
                });
                let data = base64::engine::general_purpose::STANDARD.encode(png);
                Ok(CallToolResult::success(vec![
                    ContentBlock::text(info.to_string()),
                    ContentBlock::image(data, "image/png"),
                ]))
            }
            Err(e) => tool_error(e),
        }
    }

    pub(crate) fn scratch_pick_impl(&self, a: ScratchPickArgs) -> ToolResult {
        if a.points.is_empty() || a.points.len() > 64 {
            return tool_error("give 1..=64 points");
        }
        let pad = self.scratch.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ed) = pad.as_ref() else {
            return tool_error("the scratch pad is empty: paint on it with scratch_paint first");
        };
        let doc = ed.document();
        let mut colors = Vec::with_capacity(a.points.len());
        for [x, y] in a.points {
            match doc.pick_color(x, y, None) {
                Ok(Some(p)) => {
                    let [r, g, b, _] = sumi_core::document::unpremultiply_u8(p);
                    colors.push(json!(format!("#{r:02x}{g:02x}{b:02x}")));
                }
                Ok(None) => colors.push(json!(null)),
                Err(e) => return tool_error(e),
            }
        }
        if self.attached {
            ok_json(json!({"colors": colors, "pad": [doc.width, doc.height]}))
        } else {
            ok_json(json!({ "colors": colors }))
        }
    }
}
