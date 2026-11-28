//! A disposable brush test card. This module never accesses the server editor.

use base64::Engine as _;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};
use sumi_core::brush::{ShapeKind, ToolKind};
use sumi_core::texture::{self, Kind};
use sumi_core::{BrushParams, Color, Command, Document, Editor, Outcome, StrokePoint, Target, io};

use crate::args::PreviewBrushArgs;
use crate::presets::complete_brush;
use crate::response::{ToolResult, tool_error};

const GAP: u32 = 8;
const DEFAULT_GROUND: [Color; 2] = [Color([0x4a, 0x6f, 0xa5]), Color([0xd9, 0xa4, 0x41])];

pub(super) fn preview(a: PreviewBrushArgs) -> ToolResult {
    match render(a) {
        Ok((info, png)) => Ok(CallToolResult::success(vec![
            ContentBlock::text(info.to_string()),
            ContentBlock::image(
                base64::engine::general_purpose::STANDARD.encode(png),
                "image/png",
            ),
        ])),
        Err(e) => tool_error(e),
    }
}

fn resolve(value: Value) -> Result<BrushParams, String> {
    let brush: BrushParams = serde_json::from_value(value).map_err(|e| e.to_string())?;
    brush.validate().map_err(|e| e.to_string())?;
    // The engine deliberately falls back to round dabs for missing assets.
    // A test bench must refuse that fallback or it would misrepresent the asset.
    if let Some(s) = &brush.shape {
        if s.bristle.direction > 2 {
            return Err("brush.shape.bristle.direction must be in 0..=2".into());
        }
        let found = match s.kind {
            ShapeKind::Blot => texture::texture(Kind::Blot, &s.name).is_some(),
            ShapeKind::Bristle => texture::bristle(&s.name).is_some(),
        };
        if !found {
            return Err(format!(
                "brush.shape: unknown or unreadable {:?} asset {:?}",
                s.kind, s.name
            ));
        }
    }
    if let Some(name) = brush.texture.as_ref().and_then(|t| t.name.as_ref())
        && texture::texture(Kind::BrushTexture, name).is_none()
    {
        return Err(format!(
            "brush.texture: unknown or unreadable asset {name:?}"
        ));
    }
    if let Some(sc) = &brush.scatter
        && !sc.shape.is_empty()
        && texture::texture(
            if brush.details.image_shape {
                Kind::BrushShape
            } else {
                Kind::Scatter
            },
            &sc.shape,
        )
        .is_none()
    {
        return Err(format!(
            "brush.scatter.shape: unknown or unreadable asset {:?}",
            sc.shape
        ));
    }
    Ok(brush)
}

/// Settings that do nothing with this brush. Only settings that differ
/// from the tool's own defaults are mentioned: a default the caller never
/// touched is not worth a warning.
fn notes(b: &BrushParams) -> Vec<&'static str> {
    let d = b.tool.preset();
    let mut notes = Vec::new();
    let mixing_changed = b.blending != d.blending
        || b.dilution != d.dilution
        || b.persistence != d.persistence
        || b.blend_by_pressure != d.blend_by_pressure
        || b.blur_pressure != d.blur_pressure;
    if !b.tool.mixes() {
        if mixing_changed {
            notes.push("blending, dilution, persistence, blend_by_pressure and blur_pressure have no effect with this tool.");
        }
    } else if !b.blend_by_pressure && b.blur_pressure != d.blur_pressure {
        notes.push("blur_pressure has no effect while blend_by_pressure is false.");
    }
    if matches!(b.tool, ToolKind::Brush | ToolKind::Watercolor)
        && b.blending == 1.0
        && b.dilution == 1.0
    {
        notes.push("color has no effect at blending = dilution = 1: this brush uses existing layer colour and leaves empty paper unpainted.");
    }
    if !b.size_by_pressure && b.min_size != d.min_size {
        notes.push("min_size has no effect while size_by_pressure is false.");
    }
    if !b.density_by_pressure && b.min_density != d.min_density {
        notes.push("min_density has no effect while density_by_pressure is false.");
    }
    if b.tool != ToolKind::EffectPen && b.blend != d.blend {
        notes.push("blend has no effect except with effect_pen.");
    }
    if b.scatter.is_some() && b.tool != ToolKind::Scatter && !b.details.image_shape {
        notes.push("scatter has no effect except with the scatter tool.");
    }
    if let Some(s) = &b.shape {
        if s.kind == ShapeKind::Blot {
            if s.bristle != Default::default() {
                notes.push("shape.bristle has no effect when shape.kind is blot.");
            }
        } else if s.bristle.direction == 2 {
            notes.push("Test card points omit tip_angle, so bristle direction 2 uses zero degrees on this card.");
        }
    }
    if b.texture.as_ref().is_some_and(|t| t.name.is_none()) {
        notes.push(
            "texture without a name has no effect: the test card has no layer paper texture.",
        );
    }
    if b.erases()
        || b.tool == ToolKind::Blur
        || (b.tool == ToolKind::Smudge && !b.details.smudge_coloring)
    {
        notes.push("color has no effect with this tool; the painted bands provide pigment to erase, blur or smudge.");
    }
    if b.tool.binary() {
        notes.push(
            "Binary tools ignore hardness, spacing, sharpness, ver1_density, amplify, shape and texture.",
        );
    }
    if b.tool == ToolKind::Scatter {
        notes.push("Scatter spread may extend beyond a row or the bounded card and be clipped.");
    }
    notes
}

fn card_size(size: f32) -> (u32, u32) {
    // Keep true brush sizes, including 1000 px, but bound the temporary raster.
    // At the cap the stroke is shorter in brush diameters; rows still fit.
    (
        (size * 8.0).ceil().clamp(320.0, 4096.0) as u32,
        (size * 10.0).ceil().clamp(480.0, 6144.0) as u32,
    )
}

fn render(a: PreviewBrushArgs) -> Result<(Value, Vec<u8>), String> {
    if !(1..=3).contains(&a.brushes.len()) {
        return Err(format!(
            "brushes must contain 1..=3 brushes, got {}: one card holds three, call preview_brush again for the rest",
            a.brushes.len()
        ));
    }
    let max = a.max_size.unwrap_or(768);
    if !(16..=2048).contains(&max) {
        return Err("max_size must be in 16..=2048".into());
    }
    let background = a.background.unwrap_or(Color::WHITE);
    let bands = a.bands.as_deref().unwrap_or(&DEFAULT_GROUND);
    if !(2..=8).contains(&bands.len()) {
        return Err("bands must contain 2..=8 colors (#rrggbb), left to right".into());
    }
    let all_rows = a.bands.is_some();
    let brushes = a
        .brushes
        .into_iter()
        .enumerate()
        .map(|(i, v)| resolve(v).map_err(|e| format!("brush {} (brushes[{}]): {e}", i + 1, i)))
        .collect::<Result<Vec<_>, _>>()?;
    let (cw, ch) = card_size(brushes.iter().map(|b| b.size).fold(0.0, f32::max));
    let count = brushes.len() as u32;
    let scale = (f64::from(max) / f64::from((cw * count + GAP * (count - 1)).max(ch))).min(1.0);
    // Reserve at least one output pixel for each neutral separator.
    let gap = (f64::from(GAP) * scale).floor().max(1.0) as u32;
    let scale = scale.min(f64::from(max - gap * (count - 1)) / f64::from(cw * count));
    let pw = ((f64::from(cw) * scale).floor() as u32).max(1);
    let ph = ((f64::from(ch) * scale).floor() as u32).max(1);
    let width = pw * count + gap * (count - 1);
    let mut rgba = [224, 224, 224, 255].repeat((width * ph) as usize);
    let mut panels = Vec::new();
    for (i, brush) in brushes.iter().enumerate() {
        // Render sequentially and shrink before assembly, so three panels do
        // not require three full-size documents or a huge contact-sheet raster.
        let (ed, pressure_notes) = paint_card(brush, (cw, ch), background, bands, all_rows)
            .map_err(|e| format!("brush {} (brushes[{i}]): {e}", i + 1))?;
        let pixels = io::downscale_rgba(&ed.document().render_rgba8(), cw, ch, pw, ph);
        let x = i as u32 * (pw + gap);
        for y in 0..ph {
            let dst = ((y * width + x) * 4) as usize;
            let src = (y * pw * 4) as usize;
            rgba[dst..dst + (pw * 4) as usize]
                .copy_from_slice(&pixels[src..src + (pw * 4) as usize]);
        }
        let mut notes: Vec<String> = notes(brush).into_iter().map(str::to_owned).collect();
        notes.extend(pressure_notes);
        panels.push(json!({
            "brush_index": i + 1, "image_region": [x, 0, x + pw, ph],
            "effective": complete_brush(brush), "notes": notes,
        }));
    }
    let info = json!({
        "panel_order": (1..=count).collect::<Vec<_>>(), "card_size": [cw, ch],
        "card_size_limit": [4096, 6144], "image_size": [width, ph], "gap": gap,
        "panels": panels,
        "rows": ["pressure 0 -> 1 -> 0", "S curve, full pressure, one pass",
                 "left-to-right across painted bands, full pressure",
                 "same straight stroke twice, full pressure (compare with the one-pass S curve)"],
        "ground": bands, "background": background, "bands_on_all_rows": all_rows,
        "paper": "solid background, no paper texture; ground and strokes share one layer",
    });
    let png = io::encode_png(&rgba, width, ph).map_err(|e| e.to_string())?;
    Ok((info, png))
}

fn paint_card(
    brush: &BrushParams,
    (w, h): (u32, u32),
    background: Color,
    bands: &[Color],
    all_rows: bool,
) -> sumi_core::Result<(Editor, Vec<String>)> {
    let mut ed = Editor::new(Document::new(w, h, Some(background))?);
    ed.set_history_limit(1);
    let (wf, hf) = (w as f32, h as f32);
    let margin = (wf * 0.1).max(brush.size * 0.65);
    let x0 = margin;
    let x1 = wf - margin;
    // Sumi test-card layout. Keep the original two-color mixing row by default.
    let (ground_y, ground_h) = if all_rows {
        ((hf * 0.04) as u32, (hf * 0.92) as u32)
    } else {
        ((hf * 0.54) as u32, (hf * 0.20) as u32)
    };
    let ground_w = (wf * 0.90) as u32;
    let mut ground = Vec::with_capacity((ground_w * ground_h * 4) as usize);
    for _ in 0..ground_h {
        for x in 0..ground_w {
            let [r, g, b] = bands[((x as usize + 1) * bands.len() - 1) / ground_w as usize].0;
            ground.extend_from_slice(&[r, g, b, 255]);
        }
    }
    // Pasting onto the test layer lets mixing tools pick up the actual ground.
    let Outcome::LayerAdded { layer } = ed.apply(Command::PasteImage {
        name: Some("Brush test card".into()),
        above: None,
        x: ((w - ground_w) / 2) as i32,
        y: ground_y as i32,
        width: ground_w,
        height: ground_h,
        rgba: ground,
    })?
    else {
        unreachable!("paste adds a raster layer")
    };
    let path = |row: f32, curve: bool, pressure: bool| {
        (0..=96)
            .map(|i| {
                let t = i as f32 / 96.0;
                StrokePoint {
                    tip_angle: None,
                    x: x0 + (x1 - x0) * t,
                    y: hf
                        * (row
                            + if curve {
                                0.07 * (t * std::f32::consts::TAU).sin()
                            } else {
                                0.0
                            }),
                    pressure: if pressure {
                        1.0 - (2.0 * t - 1.0).abs()
                    } else {
                        1.0
                    },
                }
            })
            .collect::<Vec<_>>()
    };
    let mut notes = Vec::new();
    for (i, points) in [
        path(0.12, false, true),
        path(0.36, true, false),
        path(0.64, false, false),
        path(0.89, false, false),
        path(0.89, false, false),
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(note) = crate::stroke_notes::low_pressure_note(brush, &points) {
            notes.push(format!("stroke {}: {note}", i + 1));
        }
        ed.apply(Command::Stroke {
            layer,
            brush: brush.clone(),
            points,
            target: Target::Pixels,
            symmetry: None,
        })?;
    }
    Ok((ed, notes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SumiServer, presets};
    use std::sync::atomic::Ordering;

    fn args(brushes: Vec<Value>) -> PreviewBrushArgs {
        PreviewBrushArgs {
            brushes,
            background: None,
            bands: None,
            max_size: None,
        }
    }

    #[test]
    fn identical_calls_have_identical_png_bytes() {
        let brushes = vec![
            json!({"size": 20, "density": 0.4}),
            json!({"tool": "watercolor", "size": 30}),
        ];
        let a = render(args(brushes.clone())).unwrap();
        let b = render(args(brushes)).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn seeded_bristles_and_scatter_are_repeatable_without_sai_assets() {
        // These tiny synthetic fixtures exercise the random placement paths;
        // presets themselves never load them. No other unit test loads assets.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/preview-test-assets");
        std::fs::create_dir_all(root.join("bristle")).unwrap();
        std::fs::create_dir_all(root.join("scatter")).unwrap();
        let row = (63usize * 3).div_ceil(4) * 4;
        let mut bmp = vec![0u8; 54 + row * 63];
        bmp[..2].copy_from_slice(b"BM");
        let len = bmp.len() as u32;
        for (offset, value) in [(2, len), (10, 54), (14, 40), (18, 63), (22, 63)] {
            bmp[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        bmp[54..].fill(255);
        for (x, y) in [(15, 20), (31, 31), (43, 40), (22, 47)] {
            let offset = 54 + y * row + x * 3;
            bmp[offset..offset + 3].fill(0);
        }
        std::fs::write(root.join("bristle/preview-tufts.bmp"), bmp).unwrap();
        let stamp = texture::Texture {
            width: 3,
            height: 3,
            gray: vec![0, 255, 0, 255, 255, 255, 0, 255, 0],
        };
        std::fs::write(root.join("scatter/preview-cross.bmp"), stamp.to_bmp()).unwrap();
        struct RestoreRoots(Vec<std::path::PathBuf>);
        impl Drop for RestoreRoots {
            fn drop(&mut self) {
                texture::set_roots(self.0.clone());
            }
        }
        let _restore = RestoreRoots(texture::roots());
        texture::set_roots(vec![root]);
        let brushes = vec![
            json!({"size": 24, "shape": {"kind": "bristle", "name": "preview-tufts", "bristle": {"randomize": 0.9}}}),
            json!({"tool": "scatter", "size": 12, "scatter": {"shape": "preview-cross", "scattering": 0.8, "size_jitter": 0.5}}),
        ];
        assert_eq!(
            render(args(brushes.clone())).unwrap(),
            render(args(brushes)).unwrap()
        );
    }

    #[test]
    fn one_and_three_panels_keep_order_and_grow_in_width() {
        let brush = |color| json!({"color": color, "size": 10});
        let (one, _) = render(args(vec![brush("#ff0000")])).unwrap();
        let (three, png) = render(args(vec![
            brush("#ff0000"),
            brush("#00ff00"),
            brush("#0000ff"),
        ]))
        .unwrap();
        assert_eq!(one["panel_order"], json!([1]));
        assert_eq!(three["panel_order"], json!([1, 2, 3]));
        assert_eq!(one["panels"].as_array().unwrap().len(), 1);
        assert_eq!(three["panels"].as_array().unwrap().len(), 3);
        assert!(three["image_size"][0].as_u64() > one["image_size"][0].as_u64());
        let (w, h, rgba) = io::decode_png(&png).unwrap();
        assert_eq!(three["image_size"], json!([w, h]));
        for (i, color) in ["#ff0000", "#00ff00", "#0000ff"].into_iter().enumerate() {
            let panel = &three["panels"][i];
            assert_eq!(panel["effective"]["color"], color);
            let x0 = panel["image_region"][0].as_u64().unwrap() as u32;
            let x1 = panel["image_region"][2].as_u64().unwrap() as u32;
            let o = ((h * 89 / 100 * w + (x0 + x1) / 2) * 4) as usize;
            assert!(rgba[o + i] > 240, "{color}: {:?}", &rgba[o..o + 4]);
            assert!(rgba[o + (i + 1) % 3] < 20);
            if i < 2 {
                let o = (x1 * 4) as usize;
                assert_eq!(&rgba[o..o + 4], &[224, 224, 224, 255]);
            }
        }
    }

    #[test]
    fn preview_accepts_pictureless_scatter() {
        let brush = json!({
            "tool": "scatter",
            "scatter": { "shape": "" },
            "details": { "scatter_hardness": 50 }
        });
        let result = render(args(vec![brush]));
        assert!(
            result.is_ok(),
            "pictureless scatter preview: {:?}",
            result.err()
        );
    }

    #[test]
    fn invalid_brush_names_the_entry_and_reason() {
        for (bad, reason) in [
            (json!({"size": -1}), "brush.size"),
            (json!({"density": "opaque"}), "invalid type"),
            (json!({"unknown_option": true}), "unknown field"),
            (
                json!({"shape": {"name": "__missing_preview_asset__"}}),
                "brush.shape",
            ),
            (
                json!({"shape": {"kind": "bristle", "name": "__missing_preview_asset__"}}),
                "brush.shape",
            ),
            (
                json!({"texture": {"name": "__missing_preview_asset__"}}),
                "brush.texture",
            ),
            (
                json!({"tool": "scatter", "scatter": {"shape": "__missing_preview_asset__"}}),
                "brush.scatter.shape",
            ),
        ] {
            let error = render(args(vec![json!({}), bad])).unwrap_err();
            assert!(error.contains("brush 2 (brushes[1])"), "{error}");
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn limits_and_card_scaling_are_explicit() {
        for n in [0, 4] {
            assert!(
                render(args(vec![json!({}); n]))
                    .unwrap_err()
                    .contains("1..=3")
            );
        }
        for max_size in [0, 15, 2049] {
            let mut a = args(vec![json!({})]);
            a.max_size = Some(max_size);
            assert!(render(a).unwrap_err().contains("max_size"));
        }
        for max_size in [16, 2048] {
            let mut a = args(vec![json!({}); 3]);
            a.max_size = Some(max_size);
            let (_, png) = render(a).unwrap();
            let (w, h, _) = io::decode_png(&png).unwrap();
            assert!(w.max(h) <= max_size);
        }
        let small = card_size(5.0);
        let large = card_size(300.0);
        assert!(large.0 > small.0 && large.1 > small.1);
        assert_eq!(card_size(1000.0), (4096, 6144));
    }

    #[test]
    fn defaults_and_inactive_setting_notes_are_returned() {
        let (info, _) = render(args(vec![
            json!({"tool": "watercolor"}),
            json!({"texture": {}, "blending": 0.8}),
        ]))
        .unwrap();
        let effective: BrushParams =
            serde_json::from_value(info["panels"][0]["effective"].clone()).unwrap();
        assert_eq!(effective, ToolKind::Watercolor.preset());
        assert_eq!(effective.min_size, 0.6);
        let pencil = &info["panels"][1]["effective"];
        assert_eq!(pencil["size"], 1.0);
        assert_eq!(pencil["sharpness"], 0.5);
        assert!(
            info["panels"][0]["notes"]
                .to_string()
                .contains("48 of 97 points have pressure below blur_pressure 0.5")
        );
        let notes = info["panels"][1]["notes"].to_string();
        assert!(notes.contains("blending, dilution, persistence"));
        assert!(notes.contains("no layer paper texture"));
        // only settings the caller changed from the tool's defaults are noted
        let b: BrushParams =
            serde_json::from_value(json!({"shape": {"name": "unused", "kind": "blot"}})).unwrap();
        assert!(super::notes(&b).is_empty(), "{:?}", super::notes(&b));
        let b: BrushParams = serde_json::from_value(
            json!({"shape": {"name": "unused", "kind": "blot", "bristle": {"hair_min": 0.5}}}),
        )
        .unwrap();
        assert!(super::notes(&b).iter().any(|s| s.contains("shape.bristle")));
        let schema = serde_json::to_value(schemars::schema_for!(PreviewBrushArgs)).unwrap();
        assert_eq!(schema["properties"]["brushes"]["minItems"], 1);
        assert_eq!(schema["properties"]["brushes"]["maxItems"], 3);
        assert!(schema["$defs"]["BrushParams"]["properties"]["tool"].is_object());
    }

    #[test]
    fn every_preset_is_complete_valid_and_paints() {
        let schema = serde_json::to_value(schemars::schema_for!(BrushParams)).unwrap();
        for preset in presets::all() {
            let value = complete_brush(&preset.brush);
            let brush: BrushParams = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(brush, preset.brush);
            brush.validate().unwrap();
            for key in schema["properties"].as_object().unwrap().keys() {
                assert!(value.get(key).is_some(), "{} missing {key}", preset.name);
            }
            assert!(brush.shape.is_none() && brush.texture.is_none() && brush.scatter.is_none());
            let (info, png) = render(args(vec![value])).unwrap();
            assert_eq!(info["panels"].as_array().unwrap().len(), 1);
            check_preset_sample(&preset, &png);
        }
    }

    fn check_preset_sample(preset: &presets::Preset, png: &[u8]) {
        let (w, h, rgba) = io::decode_png(png).unwrap();
        let pixel = |x: u32, y: u32| {
            let o = ((y * w + x) * 4) as usize;
            <[u8; 4]>::try_from(&rgba[o..o + 4]).unwrap()
        };
        let ground_y = (h as f32 * 0.64) as u32;
        match preset.name {
            "铺色" | "厚涂" => {
                for x in [w / 4, w * 3 / 4] {
                    assert_eq!(pixel(x, ground_y)[..3], preset.brush.color.0);
                }
            }
            "柔和混色" => {
                // Blue must actually cross onto the gold half, while blank
                // paper stays blank: this preset is an existing-paint blender.
                let dragged = pixel(w / 2 + preset.brush.size as u32 / 4, ground_y);
                assert!(
                    dragged[0] < DEFAULT_GROUND[1].0[0] - 15
                        && dragged[2] > DEFAULT_GROUND[1].0[2] + 10
                );
                assert_eq!(pixel(w / 2, h * 36 / 100), [255; 4]);
            }
            "点彩" => {
                let xs = w / 5..w * 2 / 5;
                // Antialiased dab edges leave narrow, nearly bare gaps; count
                // visibly exposed ground rather than only perfectly untouched pixels.
                let change = |x| {
                    pixel(x, ground_y)
                        .into_iter()
                        .zip(DEFAULT_GROUND[0].0.into_iter().chain([255]))
                        .map(|(a, b)| a.abs_diff(b))
                        .max()
                        .unwrap()
                };
                let holes = xs.clone().filter(|&x| change(x) <= 8).count();
                let paint = xs.filter(|&x| change(x) >= 20).count();
                assert!(holes > 5 && paint > 5, "broken coverage must reveal ground");
            }
            "细线" => {
                let ink = (h / 3..h * 2 / 5)
                    .filter(|&y| pixel(w / 2, y) != [255; 4])
                    .count();
                assert!((1..=5).contains(&ink), "thin line covers {ink} rows");
            }
            "薄罩染" => {
                let single = pixel(w / 2, h * 36 / 100);
                let double = pixel(w / 2, h * 89 / 100);
                assert!(single[1] > 180 && double[1] < single[1] - 10);
                let over_blue = pixel(w / 4, ground_y);
                let over_gold = pixel(w * 3 / 4, ground_y);
                assert!(
                    over_gold[0] > over_blue[0] + 80,
                    "both grounds must remain visible"
                );
            }
            name => panic!("sample assertions missing for {name}"),
        }
    }

    #[tokio::test]
    async fn tools_through_mcp_leave_document_and_history_untouched() {
        use rmcp::{ServiceExt, model::CallToolRequestParams};
        let mut ed = Editor::new(Document::new(64, 64, Some(Color::WHITE)).unwrap());
        let layer = ed.document().layers[0].id;
        ed.apply(Command::Fill {
            layer,
            color: Color([25, 50, 75]),
            opacity: 0.8,
            target: Target::Pixels,
        })
        .unwrap();
        ed.apply(Command::SelectRect {
            x0: 4.5,
            y0: 7.0,
            x1: 21.5,
            y1: 30.0,
            combine: Default::default(),
        })
        .unwrap();
        ed.apply(Command::AddLayer {
            name: Some("Keep redo".into()),
            above: None,
            parent: None,
        })
        .unwrap();
        let redo_state = ed.state_id();
        ed.undo().unwrap();
        assert!(ed.can_undo() && ed.can_redo());
        let server = SumiServer::with_editor(ed);
        server.unseen_strokes.store(7, Ordering::Relaxed);
        let snapshot = || {
            let ed = server.lock();
            (
                ed.state_id(),
                SumiServer::info_json(&ed),
                ed.document().render_rgba8(),
                io::mask_preview_png(ed.document().selection(), 64, 64, 64).unwrap(),
                ed.history_memory(),
                ed.undo_label(),
                ed.redo_label(),
            )
        };
        let before = snapshot();
        let (server_io, client_io) = tokio::io::duplex(1 << 22);
        let serving = server.clone();
        let task = tokio::spawn(async move {
            let running = serving.serve(server_io).await.unwrap();
            running.waiting().await.unwrap();
        });
        let client = ().serve(client_io).await.unwrap();
        for brushes in [
            json!([{}, {"tool": "watercolor"}]),
            json!([{}, {"size": -1}]),
        ] {
            let result = client
                .call_tool(
                    CallToolRequestParams::new("preview_brush")
                        .with_arguments(json!({"brushes": brushes}).as_object().unwrap().clone()),
                )
                .await
                .unwrap();
            assert_eq!(
                result.is_error == Some(true),
                brushes[1].get("size").is_some()
            );
            assert_eq!(snapshot(), before);
            assert_eq!(server.unseen_strokes.load(Ordering::Relaxed), 7);
        }
        let result = client
            .call_tool(CallToolRequestParams::new("list_brush_presets"))
            .await
            .unwrap();
        let result = serde_json::to_value(result).unwrap();
        let listed: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        // the built-in list, plus this session's saved presets (none)
        let mut expected = presets::list();
        expected["saved"] = json!([]);
        assert_eq!(listed, expected);
        assert_eq!(snapshot(), before);
        {
            let mut ed = server.lock();
            ed.redo().unwrap();
            assert_eq!(ed.state_id(), redo_state);
            ed.undo().unwrap();
        }
        assert_eq!(snapshot(), before);
        client.cancel().await.unwrap();
        task.await.unwrap();
    }

    #[test]
    #[ignore = "writes brush cards for visual inspection under target/preset-samples"]
    fn write_preset_samples() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/preset-samples");
        std::fs::create_dir_all(&dir).unwrap();
        for preset in presets::all() {
            let (info, png) = render(args(vec![complete_brush(&preset.brush)])).unwrap();
            std::fs::write(dir.join(format!("{}.png", preset.name)), png).unwrap();
            std::fs::write(
                dir.join(format!("{}.json", preset.name)),
                serde_json::to_vec_pretty(&info).unwrap(),
            )
            .unwrap();
            println!("{}: {}", preset.name, preset.usage);
        }
    }
}
