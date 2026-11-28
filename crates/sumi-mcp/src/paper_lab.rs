//! A strength ladder of one paper texture on a scratch document, so the
//! number can be chosen by eye instead of by guess.

use base64::Engine as _;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::json;
use sumi_core::layer::PaperTexture;
use sumi_core::texture::{self, Kind};
use sumi_core::{Color, Command, Document, Editor, Outcome, Target, io};

use crate::args::PreviewPaperArgs;
use crate::response::{ToolResult, tool_error};

/// Swatch side and gap, in pixels (shown 1:1).
const SWATCH: u32 = 160;
const GAP: u32 = 8;

pub(crate) fn preview_paper(a: PreviewPaperArgs) -> ToolResult {
    if texture::texture(Kind::Paper, &a.name).is_none() {
        return tool_error(format!(
            "no paper texture {:?} on this computer (list_assets kind \"paper\" lists them)",
            a.name
        ));
    }
    let strengths = a.strengths.unwrap_or_else(|| vec![10, 25, 50, 75, 100]);
    if strengths.is_empty() || strengths.len() > 6 || strengths.iter().any(|&s| s > 100) {
        return tool_error("strengths: 1..=6 values, each 0..=100 (percent, as set_paper)");
    }
    let scale = a.scale.unwrap_or(100);
    if !(10..=500).contains(&scale) {
        return tool_error("scale must be in 10..=500 (percent, 100 = the texture's own size)");
    }
    let color = a.color.unwrap_or(Color([0xb0, 0x8a, 0x6a]));
    let n = strengths.len() as u32;
    let w = n * SWATCH + (n - 1) * GAP;
    let run = || -> sumi_core::Result<Editor> {
        let mut ed = Editor::new(Document::new(w, SWATCH, Some(Color::WHITE))?);
        ed.set_history_limit(1);
        for (i, &s) in strengths.iter().enumerate() {
            let x0 = f64::from(i as u32 * (SWATCH + GAP));
            let Outcome::LayerAdded { layer } = ed.apply(Command::AddLayer {
                name: None,
                above: None,
                parent: None,
            })?
            else {
                unreachable!("add_layer adds a layer")
            };
            ed.apply(Command::SelectRect {
                x0,
                y0: 0.0,
                x1: x0 + f64::from(SWATCH),
                y1: f64::from(SWATCH),
                combine: Default::default(),
            })?;
            ed.apply(Command::Fill {
                layer,
                color,
                opacity: 1.0,
                target: Target::Pixels,
            })?;
            ed.apply(Command::Deselect)?;
            ed.apply(Command::SetPaper {
                layer,
                paper: Some(PaperTexture {
                    name: a.name.clone(),
                    strength: s,
                    scale,
                    flag: 0,
                }),
            })?;
        }
        Ok(ed)
    };
    let ed = match run() {
        Ok(ed) => ed,
        Err(e) => return tool_error(e),
    };
    let rgba = ed.document().render_rgba8();
    let png = match io::encode_png(&rgba, w, SWATCH) {
        Ok(p) => p,
        Err(e) => return tool_error(e),
    };
    let info = json!({
        "paper": a.name,
        "scale": scale,
        "color": color.to_string(),
        "strengths": strengths,
        "image": [w, SWATCH],
        "layout": format!("{SWATCH} px swatches left to right in the order of `strengths`, {GAP} px apart, shown 1:1"),
    });
    Ok(CallToolResult::success(vec![
        ContentBlock::text(info.to_string()),
        ContentBlock::image(
            base64::engine::general_purpose::STANDARD.encode(png),
            "image/png",
        ),
    ]))
}
