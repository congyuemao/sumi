//! A reference picture kept beside the document (never part of it: not
//! composited, saved or exported), placed over the canvas so the same
//! canvas area can be compared with the painting; and views of chosen
//! layers only.

use std::collections::HashSet;

use base64::Engine as _;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::json;
use sumi_core::{Document, Layer, LayerId, io};

use crate::SumiServer;
use crate::args::{CompareMode, CompareViewArgs, SetReferenceArgs};
use crate::files::absolute;
use crate::response::{ToolResult, ok_json, tool_error};
use crate::view;
use crate::window::ReferencePixels;

/// The reference picture and where it lies over the canvas.
pub struct Reference {
    pub image: ReferencePixels,
    /// Canvas position of its top-left corner.
    x: f64,
    y: f64,
    /// Canvas pixels per reference pixel.
    scale: f64,
}

impl Reference {
    /// The reference pixel under canvas pixel (cx, cy), if any.
    fn at(&self, cx: u32, cy: u32) -> Option<[u8; 4]> {
        let rx = (f64::from(cx) + 0.5 - self.x) / self.scale;
        let ry = (f64::from(cy) + 0.5 - self.y) / self.scale;
        if rx < 0.0
            || ry < 0.0
            || rx >= f64::from(self.image.width)
            || ry >= f64::from(self.image.height)
        {
            return None;
        }
        let i = ((ry as u32 * self.image.width + rx as u32) * 4) as usize;
        self.image
            .rgba
            .get(i..i + 4)
            .map(|p| [p[0], p[1], p[2], p[3]])
    }

    /// The reference over the canvas area `region` as straight RGBA (a
    /// neutral grey where it does not reach).
    fn crop(&self, [x0, y0, x1, y1]: [u32; 4]) -> Vec<u8> {
        let mut out = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
        for y in y0..y1 {
            for x in x0..x1 {
                out.extend_from_slice(&self.at(x, y).unwrap_or([128, 128, 128, 255]));
            }
        }
        out
    }

    fn info(&self) -> serde_json::Value {
        json!({
            "size": [self.image.width, self.image.height],
            "at": [self.x, self.y],
            "scale": self.scale,
            "covers": [
                self.x,
                self.y,
                self.x + f64::from(self.image.width) * self.scale,
                self.y + f64::from(self.image.height) * self.scale,
            ],
        })
    }
}

/// A copy of `doc` showing only the layers `ids` (with everything inside
/// a listed folder, and the folders around them); the paper stays.
pub(crate) fn only_layers(doc: &Document, ids: &[LayerId]) -> Result<Document, String> {
    for &id in ids {
        doc.layer(id).map_err(|e| e.to_string())?;
    }
    let keep: HashSet<LayerId> = ids.iter().copied().collect();
    fn show(layers: &mut [Layer], keep: &HashSet<LayerId>, inside: bool) -> bool {
        let mut any = false;
        for l in layers {
            let me = inside || keep.contains(&l.id);
            let shown = match &mut l.children {
                Some(children) => show(children, keep, me) || me,
                None => me,
            };
            l.props.visible = shown;
            any |= shown;
        }
        any
    }
    let mut copy = doc.clone();
    show(&mut copy.layers, &keep, false);
    Ok(copy)
}

/// Straight RGBA of the canvas area `region`, of all visible layers or of
/// `layers` only.
pub(crate) fn painting(
    doc: &Document,
    region: [u32; 4],
    layers: Option<&[LayerId]>,
) -> Result<Vec<u8>, String> {
    if u64::from(region[2] - region[0]) * u64::from(region[3] - region[1]) > 1 << 26 {
        return Err("Out of memory: compare a smaller region of the reference image.".into());
    }
    Ok(match layers {
        Some(ids) => only_layers(doc, ids)?.render_region_rgba8(region),
        None => doc.render_region_rgba8(region),
    })
}

impl SumiServer {
    pub(crate) fn set_reference_impl(&self, a: SetReferenceArgs) -> ToolResult {
        if a.window.is_some() && !self.attached {
            return tool_error("set_reference.window requires --attach");
        }
        if a.window.is_some() && (a.clear || a.path.is_some() || a.png_base64.is_some()) {
            return tool_error("give window alone as the reference source");
        }
        let mut slot = self.reference.lock().unwrap_or_else(|e| e.into_inner());
        if a.clear {
            *slot = None;
            if self.attached {
                self.changes().close_reference = true;
            }
            return ok_json(json!({ "reference": null }));
        }
        let image = if let Some(id) = a.window {
            let Some((_, image)) = self
                .window
                .as_ref()
                .and_then(|w| w.selected_reference.as_ref())
                .filter(|(i, _)| *i == id)
            else {
                return tool_error(format!(
                    "no reference window with id {id}; see window_state.references"
                ));
            };
            image.clone()
        } else {
            let bytes = match (&a.path, &a.png_base64) {
                (Some(p), None) => {
                    match absolute(p).and_then(|p| std::fs::read(&p).map_err(|e| e.to_string())) {
                        Ok(b) => b,
                        Err(e) => return tool_error(format!("cannot read {p}: {e}")),
                    }
                }
                (None, Some(b)) => match base64::engine::general_purpose::STANDARD.decode(b) {
                    Ok(b) => b,
                    Err(e) => return tool_error(format!("png_base64 is not valid base64: {e}")),
                },
                _ => {
                    return tool_error(
                        "give exactly one of `path` and `png_base64` (or clear: true)",
                    );
                }
            };
            let decoded = match (&self.window, &a.path) {
                (Some(w), Some(_)) => io::decode_image_with_limit(&bytes, w.reference_budget),
                _ => io::decode_image(&bytes),
            };
            let (width, height, rgba) = match decoded {
                Ok(v) => v,
                Err(e) => return tool_error(format!("{e} (the reference must be a PNG or JPEG)")),
            };
            ReferencePixels {
                width,
                height,
                rgba: std::sync::Arc::new(rgba),
            }
        };
        let (width, height) = (image.width, image.height);
        let ed = self.lock();
        let doc = ed.document();
        // default: fitted inside the canvas, from its top-left corner
        let fit = (f64::from(doc.width) / f64::from(width))
            .min(f64::from(doc.height) / f64::from(height));
        let scale = a.scale.map_or(fit, f64::from);
        let fit_window = self.attached && a.scale.is_none();
        if !(scale.is_finite() && scale > 0.0 && (fit_window || scale <= 64.0)) {
            return tool_error(format!("scale must be in (0, 64], got {scale}"));
        }
        let r = Reference {
            image,
            x: a.x.unwrap_or(0.0),
            y: a.y.unwrap_or(0.0),
            scale,
        };
        let info = r.info();
        if self.attached
            && let Some(p) = a.path
        {
            self.changes().open_reference = Some((p.into(), r));
        } else {
            *slot = Some(r);
        }
        ok_json(json!({
            "reference": info,
            "note": "kept beside the document: not composited, saved or exported. compare_view shows it next to or over the painting; pick_color with reference: true reads it.",
        }))
    }

    pub fn commit_reference(&self, r: Reference) {
        *self.reference.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
    }

    /// Colour of the reference at canvas pixel (x, y).
    pub(crate) fn reference_color(&self, x: i32, y: i32) -> ToolResult {
        let slot = self.reference.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = slot.as_ref() else {
            return tool_error("no reference: set one with set_reference");
        };
        let p = (x >= 0 && y >= 0)
            .then(|| r.at(x as u32, y as u32))
            .flatten();
        match p {
            Some([r, g, b, a]) => ok_json(json!({
                "color": format!("#{r:02x}{g:02x}{b:02x}"),
                "rgba": [r, g, b, a],
                "source": "reference",
            })),
            None => ok_json(json!({ "color": null, "rgba": null, "source": "reference" })),
        }
    }

    pub(crate) fn compare_view_impl(&self, a: CompareViewArgs) -> ToolResult {
        let slot = self.reference.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = slot.as_ref() else {
            return tool_error("no reference: set one with set_reference");
        };
        let ed = self.lock();
        let doc = ed.document();
        let region = match view::clamp_region(doc.width, doc.height, a.region) {
            Ok(r) => r,
            Err(e) => return tool_error(e),
        };
        let max = a.max_size.unwrap_or(768).clamp(16, 2048);
        let paint = match painting(doc, region, a.layers.as_deref()) {
            Ok(p) => p,
            Err(e) => return tool_error(e),
        };
        let refc = r.crop(region);
        let (img, w, h, v) = match a.mode {
            CompareMode::SideBySide => {
                // two views of the same area at the same scale, painting
                // on the left, a 6 px gap. `max_size` is the longest side
                // of each view (splitting it between the two made a
                // portrait canvas too small to judge a face), at most 1024
                // so the whole image stays near the 2048 limit.
                let half = max.min(1024);
                let (left, v) = view::render_image(&paint, region, half, a.grid);
                let (right, _) = view::render_image(&refc, region, half, a.grid);
                let (pw, ph) = v.size;
                let w = pw * 2 + 6;
                let mut img = [255u8, 255, 255, 255].repeat((w * ph) as usize);
                for y in 0..ph {
                    for (src, dx) in [(&left, 0), (&right, pw + 6)] {
                        let s = (y * pw * 4) as usize;
                        let d = ((y * w + dx) * 4) as usize;
                        img[d..d + (pw * 4) as usize]
                            .copy_from_slice(&src[s..s + (pw * 4) as usize]);
                    }
                }
                (img, w, ph, v)
            }
            CompareMode::Overlay => {
                let k = a.opacity.unwrap_or(0.5).clamp(0.0, 1.0);
                let mixed: Vec<u8> = paint
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(refc.as_chunks::<4>().0)
                    .flat_map(|(p, q)| {
                        let m = |i: usize| {
                            (f32::from(p[i]) * (1.0 - k) + f32::from(q[i]) * k).round() as u8
                        };
                        [m(0), m(1), m(2), 255]
                    })
                    .collect();
                let (img, v) = view::render_image(&mixed, region, max, a.grid);
                (img, v.size.0, v.size.1, v)
            }
            CompareMode::Reference => {
                let (img, v) = view::render_image(&refc, region, max, a.grid);
                (img, v.size.0, v.size.1, v)
            }
        };
        let png = match io::encode_png(&img, w, h) {
            Ok(p) => p,
            Err(e) => return tool_error(e),
        };
        let info = json!({
            "mode": a.mode,
            "region": v.region,
            "image": [w, h],
            "scale": v.scale,
            "grid": v.grid,
            "layout": match a.mode {
                CompareMode::SideBySide => "left: the painting, right: the reference, same area and scale (6 px gap)",
                CompareMode::Overlay => "the reference blended over the painting by `opacity`",
                CompareMode::Reference => "the reference alone over this area",
            },
            "to_canvas": "canvas_x = region[0] + image_x / scale (right half: image_x minus its offset), canvas_y = region[1] + image_y / scale",
            "reference": r.info(),
        });
        let data = base64::engine::general_purpose::STANDARD.encode(png);
        Ok(CallToolResult::success(vec![
            ContentBlock::text(info.to_string()),
            ContentBlock::image(data, "image/png"),
        ]))
    }
}
