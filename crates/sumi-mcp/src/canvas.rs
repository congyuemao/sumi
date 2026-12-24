//! Canvas, mask, and selection image encoding and placement.

use base64::Engine as _;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::json;
use sumi_core::{Command, io};

use crate::args::{GetCanvasArgs, GetMaskArgs, GetSelectionArgs, PlaceImageArgs};
use crate::files::read_image;
use crate::response::{ToolResult, ok_json, tool_error};
use crate::{SumiServer, view};

impl SumiServer {
    pub(super) fn place_image_impl(&self, a: PlaceImageArgs) -> ToolResult {
        let bytes = match (&a.path, &a.png_base64) {
            (Some(p), None) => match read_image(p) {
                Ok(b) => b,
                Err(e) => return tool_error(format!("cannot read {p}: {e}")),
            },
            (None, Some(b)) => match base64::engine::general_purpose::STANDARD.decode(b) {
                Ok(b) => b,
                Err(e) => return tool_error(format!("png_base64 is not valid base64: {e}")),
            },
            _ => return tool_error("give exactly one of `path` and `png_base64`"),
        };
        let decoded = match a
            .path
            .as_deref()
            .and_then(|p| sumi_format::BitmapFormat::from_path(std::path::Path::new(p)))
            .or(match bytes.as_slice() {
                [b'B', b'M', ..] => Some(sumi_format::BitmapFormat::Bmp),
                [_, 0, 2, ..] => Some(sumi_format::BitmapFormat::Tga),
                _ => None,
            }) {
            Some(format) => format.decode(&bytes).map_err(|e| e.to_string()),
            None => io::decode_image(&bytes).map_err(|e| e.to_string()),
        };
        let (width, height, rgba) = match decoded {
            Ok(v) => v,
            Err(e) => return tool_error(e),
        };
        self.run(Command::PasteImage {
            name: a.name,
            above: a.above,
            x: a.x,
            y: a.y,
            width,
            height,
            rgba,
        })
    }

    pub(super) fn get_layer_mask_impl(&self, a: GetMaskArgs) -> ToolResult {
        let ed = self.lock();
        let doc = ed.document();
        let mask = match doc.layer(a.layer) {
            Ok(l) => match &l.mask {
                Some(m) => m,
                None => return tool_error(format!("layer {} has no mask", a.layer)),
            },
            Err(e) => return tool_error(e),
        };
        let max = a.max_size.unwrap_or(256).clamp(16, 1024);
        match io::mask_preview_png_with_polarity(&mask.hide, doc.width, doc.height, max, true) {
            Ok((png, w, h)) => {
                let info = json!({
                    "layer": a.layer,
                    "enabled": mask.enabled,
                    "canvas": [doc.width, doc.height],
                    "image": [w, h],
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

    pub(super) fn get_selection_impl(&self, a: GetSelectionArgs) -> ToolResult {
        let ed = self.lock();
        let doc = ed.document();
        let bounds = doc.selection_bounds();
        let mut info = json!({
            "selected": bounds.is_some(),
            "bounds": bounds.map(|(x0, y0, x1, y1)| [x0, y0, x1, y1]),
            "canvas": [doc.width, doc.height],
        });
        if !a.image {
            return ok_json(info);
        }
        let max = a.max_size.unwrap_or(256).clamp(16, 1024);
        match io::mask_preview_png(doc.selection(), doc.width, doc.height, max) {
            Ok((png, w, h)) => {
                info["image"] = json!([w, h]);
                info["scale"] = json!(f64::from(w) / f64::from(doc.width));
                let data = base64::engine::general_purpose::STANDARD.encode(png);
                Ok(CallToolResult::success(vec![
                    ContentBlock::text(info.to_string()),
                    ContentBlock::image(data, "image/png"),
                ]))
            }
            Err(e) => tool_error(e),
        }
    }

    pub(super) fn get_canvas_impl(&self, a: GetCanvasArgs) -> ToolResult {
        let max = a.max_size.unwrap_or(768).clamp(16, 2048);
        let ed = self.lock();
        let doc = ed.document();
        if a.region.is_some() || a.grid.is_some() || a.layers.is_some() {
            // only the tiles under the region are composited
            let region = match view::clamp_region(doc.width, doc.height, a.region) {
                Ok(r) => r,
                Err(e) => return tool_error(e),
            };
            let filtered = match a
                .layers
                .as_deref()
                .map(|ids| crate::reference::only_layers(doc, ids))
                .transpose()
            {
                Ok(d) => d,
                Err(e) => return tool_error(e),
            };
            return match view::document_image(filtered.as_ref().unwrap_or(doc), region, max, a.grid)
                .and_then(|(pixels, v)| v.encode(&pixels))
            {
                Ok(v) => {
                    let data = base64::engine::general_purpose::STANDARD.encode(&v.png);
                    self.saw_canvas();
                    Ok(CallToolResult::success(vec![
                        ContentBlock::text(
                            json!({
                                "canvas": [doc.width, doc.height],
                                "region": v.region,
                                "image": [v.size.0, v.size.1],
                                "scale": v.scale,
            "scale_x": v.scales[0],
            "scale_y": v.scales[1],
                                "grid": v.grid,
                                "to_canvas": "canvas_x = region[0] + image_x / scale_x, canvas_y = region[1] + image_y / scale_y",
                            })
                            .to_string(),
                        ),
                        ContentBlock::image(data, "image/png"),
                    ]))
                }
                Err(e) => tool_error(e),
            };
        }
        match io::preview_png(doc, max) {
            Ok((png, w, h)) => {
                self.saw_canvas();
                let data = base64::engine::general_purpose::STANDARD.encode(png);
                Ok(CallToolResult::success(vec![
                    ContentBlock::text(
                        json!({ "canvas": [doc.width, doc.height], "image": [w, h], "scale": view::long_scale((w, h), (doc.width, doc.height)),
 "scale_x": f64::from(w) / f64::from(doc.width),
 "scale_y": f64::from(h) / f64::from(doc.height) })
                            .to_string(),
                    ),
                    ContentBlock::image(data, "image/png"),
                ]))
            }
            Err(e) => tool_error(e),
        }
    }
}
