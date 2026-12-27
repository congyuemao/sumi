//! MCP tool methods and their single generated router.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use std::sync::atomic::Ordering;
use std::time::Instant;

use serde_json::json;
use sumi_core::{Color, Command, Document, Editor, SampleSource};

use crate::SumiServer;
use crate::args::*;
use crate::preview::ms_since;
use crate::response::{ToolResult, ok_json, tool_error};
use crate::selection::select_command;

/// Whether the tool did what it was asked; a refused stroke is not one the
/// agent still has to look at.
fn succeeded(result: &ToolResult) -> bool {
    result.as_ref().is_ok_and(|r| r.is_error != Some(true))
}

fn asset_kind(kind: &str) -> Result<sumi_core::texture::Kind, String> {
    use sumi_core::texture::Kind;
    match kind {
        "shape" => Ok(Kind::Blot),
        "texture" => Ok(Kind::BrushTexture),
        "paper" => Ok(Kind::Paper),
        "bristle" => Ok(Kind::Bristle),
        "brush_shape" => Ok(Kind::BrushShape),
        "scatter" => Ok(Kind::Scatter),
        other => Err(format!(
            "unknown asset kind {other:?}; choose paper, texture, shape, brush_shape, bristle or scatter"
        )),
    }
}

#[tool_router(vis = "pub(super)")]
impl SumiServer {
    #[tool(
        description = "Start a new blank canvas, replacing the current one (this cannot be undone). Returns the document info including the id of its first layer."
    )]
    fn new_document(&self, Parameters(a): Parameters<NewDocumentArgs>) -> ToolResult {
        let bg = if a.transparent {
            None
        } else {
            Some(a.background.unwrap_or(Color::WHITE))
        };
        match Document::new(a.width, a.height, bg) {
            Ok(doc) => {
                let mut ed = self.lock();
                if let Err(e) = self.replace_document(&mut ed, doc, None) {
                    return tool_error(e);
                }
                ok_json(Self::info_json(&ed))
            }
            Err(e) => tool_error(e),
        }
    }

    #[tool(
        description = "Canvas size, paper color, the layers, the selection bounds (null when nothing is selected) and undo/redo availability. `layers` is a flat list of the layer tree, depth first: each folder is followed by its contents, and siblings go bottom to top (without folders that is simply the stack, bottom to top). Each entry has id, parent (folder id or null), index (position among its siblings, 0 = bottom), depth (0 = top level), kind (\"raster\" or \"folder\"), name, opacity, visible, blend, clipping, pass_through (folders), has_mask, mask_enabled, tiles (painted 256 px tiles) and children (folders). Perspective guide layers also include grid (points, green/blue/red divisions, snap bytes, and four corners in canvas pixels). Symmetry layers include symm with center, angle, divisions, mirror and pixel_boundary. On these rows visible means active."
    )]
    fn document_info(&self) -> ToolResult {
        let mut info = Self::info_json(&self.lock());
        if let Some(r) = &self.recovery {
            info["recoverable"] = json!(r.candidate_count());
        }
        ok_json(info)
    }

    #[tool(
        description = "Standalone crash recovery. Omit session_id to list interrupted sessions with thumbnails. Pass a listed id to replace the current canvas (not undoable) and resume its undo/redo history."
    )]
    fn recover_session(
        &self,
        Parameters(a): Parameters<crate::recovery::RecoverArgs>,
    ) -> ToolResult {
        self.recover_impl(a)
    }

    #[tool(
        description = "Create and activate a 1-, 2- or 3-point perspective ruler layer. Returns its layer id."
    )]
    fn add_perspective_ruler(
        &self,
        Parameters(a): Parameters<AddPerspectiveRulerArgs>,
    ) -> ToolResult {
        self.add_ruler_impl(a)
    }
    #[tool(
        description = "Change a perspective ruler's controls, detection mask, VP locks or placement in one undo step. Omitted fields stay unchanged."
    )]
    fn set_perspective_ruler(
        &self,
        Parameters(a): Parameters<SetPerspectiveRulerArgs>,
    ) -> ToolResult {
        self.set_ruler_impl(a)
    }

    #[tool(
        description = "Create and activate a symmetry ruler layer. Defaults to one vertical mirror axis through the canvas center. Returns the new layer id."
    )]
    fn add_symmetry_ruler(&self, Parameters(a): Parameters<AddSymmetryRulerArgs>) -> ToolResult {
        self.add_symmetry_ruler_impl(a)
    }

    #[tool(
        description = "Change a symmetry ruler layer's center, angle, divisions, mirroring or pixel alignment in one undo step. Omitted fields keep their values."
    )]
    fn set_symmetry_ruler(&self, Parameters(a): Parameters<SetSymmetryRulerArgs>) -> ToolResult {
        self.set_symmetry_ruler_impl(a)
    }

    #[tool(
        description = "Add a 2- or 3-point perspective grid. Optional corners are four convex points in canvas pixels; divisions are green/blue/red counts (1..=100), snap is none/lines/knots. Returns the layer id. Grids are guide overlays and do not appear in exported images."
    )]
    fn add_perspective_grid(
        &self,
        Parameters(a): Parameters<AddPerspectiveGridArgs>,
    ) -> ToolResult {
        self.add_grid_impl(a)
    }

    #[tool(
        description = "Edit a perspective grid's corners, divisions or snap mode, or translate by move=[dx,dy]. Coordinates are canvas pixels; movement follows corner replacement. Omitted fields stay. Grids are guide overlays and do not appear in exported images. One undo step."
    )]
    fn set_perspective_grid(
        &self,
        Parameters(a): Parameters<SetPerspectiveGridArgs>,
    ) -> ToolResult {
        self.set_grid_impl(a)
    }

    #[tool(
        description = "Add an empty raster layer: directly above `above`, or on top of the folder `parent`, or on top of the document. Returns its id."
    )]
    fn add_layer(&self, Parameters(a): Parameters<AddLayerArgs>) -> ToolResult {
        self.run(Command::AddLayer {
            name: a.name,
            above: a.above,
            parent: a.parent,
        })
    }

    #[tool(
        description = "Add an empty folder (placed like add_layer). A normal folder composites its layers on their own, then blends the result with the folder's blend mode and opacity (and mask); a pass_through folder lets its layers blend straight onto what is below it. Clipping works among layers of the same folder. Returns the folder's id."
    )]
    fn add_folder(&self, Parameters(a): Parameters<AddFolderArgs>) -> ToolResult {
        self.run(Command::AddFolder {
            name: a.name,
            above: a.above,
            parent: a.parent,
            pass_through: a.pass_through,
        })
    }

    #[tool(
        description = "Delete a layer, or a folder with everything in it (undoable). The last raster layer cannot be deleted."
    )]
    fn delete_layer(&self, Parameters(a): Parameters<LayerArg>) -> ToolResult {
        self.run(Command::DeleteLayer { layer: a.layer })
    }

    #[tool(
        description = "Change a layer's or folder's name, opacity, visibility, blend mode, clipping, (folders only) pass_through, locks or selection_source. Omitted fields are left unchanged. Locks: \"alpha\" keeps each pixel's opacity while painting, \"paint\" refuses painting, \"position\" refuses moving/transforming, \"all\" both; document_info lists each layer's locks."
    )]
    fn set_layer(&self, Parameters(a): Parameters<SetLayerArgs>) -> ToolResult {
        self.run_look(
            Command::SetLayer {
                layer: a.layer,
                name: a.name,
                opacity: a.opacity,
                visible: a.visible,
                blend: a.blend,
                clipping: a.clipping,
                pass_through: a.pass_through,
                locks: a.locks,
                selection_source: a.selection_source,
            },
            &a.look,
        )
    }

    #[tool(
        description = "Copy a layer (or a folder with everything in it) right above it. Returns the copy's id."
    )]
    fn duplicate_layer(&self, Parameters(a): Parameters<LayerArg>) -> ToolResult {
        self.run(Command::DuplicateLayer { layer: a.layer })
    }

    #[tool(
        description = "Merge layers, like the Layer menu. mode \"down\": `layer` onto the raster layer right below it in the same folder (the result keeps the lower layer's id and properties, so its opacity, blend mode and mask now also apply to the paint of `layer`, which is removed; set the lower layer to opacity 1 first to keep the look). \"transfer_down\": the same, but `layer` stays, emptied. \"visible\": all visible top-level layers and folders into one new layer where the lowest of them was (hidden ones stay); returns its id. \"flatten\": everything into one layer, hidden layers are deleted; returns its id. Pen, shape and text layers are merged as pixels and are no longer editable afterwards; rulers, perspective grids and vector layers sumi cannot draw are never merged away: such requests are refused."
    )]
    fn merge_layers(&self, Parameters(a): Parameters<MergeArgs>) -> ToolResult {
        let cmd = match (a.mode, a.layer) {
            (MergeMode::Down | MergeMode::TransferDown, None) => {
                return tool_error("modes \"down\" and \"transfer_down\" need `layer`");
            }
            (MergeMode::Down, Some(layer)) => Command::MergeDown {
                layer,
                keep_upper: false,
            },
            (MergeMode::TransferDown, Some(layer)) => Command::MergeDown {
                layer,
                keep_upper: true,
            },
            (MergeMode::Visible, _) => Command::MergeVisible,
            (MergeMode::Flatten, _) => Command::Flatten,
        };
        self.run(cmd)
    }

    #[tool(
        description = "Modes: connected (default), enclosed (alpha <= tolerance, opaque seed falls back to connected), all_similar (ignores gap). Source also accepts marked (visible marked layers; no marks samples transparent). Bucket fill: fill the area connected to the pixel (x, y) whose color is within `tolerance` of that pixel's color, on `layer`. The area is found like the magic wand's (on the layer itself by default, or `sample_layer`, or with `merged` all visible layers), with `gap` closing small gaps in outlines and `expand` growing the fill under the line. Limited to the selection, if any; respects the layer's locks (opacity lock keeps alpha)."
    )]
    fn bucket_fill(&self, Parameters(a): Parameters<BucketArgs>) -> ToolResult {
        let source = if a.merged {
            Some(SampleSource::Flattened)
        } else {
            a.sample_layer.map(SampleSource::Layer)
        };
        self.run_look(
            Command::BucketFill {
                layer: a.layer,
                x: a.x,
                y: a.y,
                color: a.color,
                source: a.source.or(source),
                tolerance: a.tolerance.unwrap_or(0),
                mode: a.mode,
                gap: a.gap.unwrap_or(0),
                expand: a.expand.unwrap_or(0),
                omissions: a.omissions,
                antialias: a.antialias,
                ignore_filled: a.ignore_filled,
                opacity: a.opacity.unwrap_or(1.0),
            },
            &a.look,
        )
    }

    #[tool(
        description = "Put a BMP, TGA, PNG or JPEG image (a file `path`, or `png_base64`) on a new raster layer with its top-left corner at canvas pixel (x, y), like pasting; what falls outside the canvas is cut off. Returns the new layer's id."
    )]
    fn place_image(&self, Parameters(a): Parameters<PlaceImageArgs>) -> ToolResult {
        self.place_image_impl(a)
    }

    #[tool(
        description = "Read the color at pixel (x, y), like the color picker: the picture as shown (layers over the paper), or with `layer` that layer's own pixels. Returns {\"color\": \"#rrggbb\", \"rgba\": [r, g, b, a]} (straight 8-bit; a = 0 means transparent), plus pixel_pen_color (null to retain the foreground) and pixel_pen_opacity for the Pixel Art pen (use layer to sample its raw alpha), or null outside the canvas. reference: true reads the reference picture (set_reference) there instead."
    )]
    fn pick_color(&self, Parameters(a): Parameters<PickArgs>) -> ToolResult {
        if a.reference {
            return self.reference_color(a.x, a.y);
        }
        let ed = self.lock();
        match ed.document().pick_color(a.x, a.y, a.layer) {
            Ok(Some(p)) => {
                let [r, g, b, al] = sumi_core::document::unpremultiply_u8(p);
                let (pixel_rgb, opacity) = sumi_core::brush::pixel_pen_sample(p);
                ok_json(json!({
                    "color": format!("#{r:02x}{g:02x}{b:02x}"),
                    "rgba": [r, g, b, al],
                    "pixel_pen_opacity": opacity,
                    "pixel_pen_color": pixel_rgb,
                }))
            }
            Ok(None) => ok_json(json!({ "color": null, "rgba": null })),
            Err(e) => tool_error(e),
        }
    }

    #[tool(
        description = "Set a reference picture (a photo or study to paint from) beside the document: it is never composited, saved or exported and does not change the layers. It lies over the canvas at x, y with `scale` canvas pixels per picture pixel (default: fitted inside the canvas from the top-left). compare_view shows the same canvas area of the painting and the reference side by side (or blended), and pick_color with reference: true reads its colours. clear: true removes it."
    )]
    fn set_reference(&self, Parameters(a): Parameters<SetReferenceArgs>) -> ToolResult {
        self.set_reference_impl(a)
    }

    #[tool(
        description = "Compare the painting with the reference picture (set_reference) over the same canvas area at the same scale: mode \"side_by_side\" (default; painting left, reference right), \"overlay\" (reference blended over the painting by `opacity`) or \"reference\" (the reference alone). layers shows only some layers of the painting. max_size is the longest side of one view (side_by_side shows two); to judge details, pass a small `region` rather than the whole canvas. Nothing in the document changes."
    )]
    fn compare_view(&self, Parameters(a): Parameters<CompareViewArgs>) -> ToolResult {
        self.compare_view_impl(a)
    }

    #[tool(
        description = "Checkpoints of the picture, like a word processor's saved versions. action \"save\" remembers the current picture under `name`; \"list\" shows all of them (named ones, and automatic ones taken every 5 minutes while the picture changes, named auto-1, auto-2 …); \"restore\" goes back (or forward) to one: through the undo history when the state is still there (then undo/redo can move away from it again), otherwise by replacing the document with the checkpoint's copy (the undo history then starts afresh — the reply says which); \"delete\" forgets one. Save one before trying something risky, restore it if the attempt fails."
    )]
    fn checkpoint(&self, Parameters(a): Parameters<CheckpointArgs>) -> ToolResult {
        self.checkpoint_impl(a)
    }

    #[tool(
        description = "Paint on the scratch pad (调色盘 in the window): a small separate canvas (512x320 white by default) to try brush settings and mix colours before painting on the picture. Nothing here touches the document, its layers or its undo history. strokes use the same points and brush as draw_stroke, in pad pixels, including optional tip_angle in clockwise degrees from pad +X; mixing tools (brush, watercolor, marker) mix with what is on the pad, so lay two colours side by side and drag across them to mix. clear: true starts a fresh pad (size, background). Always returns a picture of the whole pad; read colours with scratch_pick."
    )]
    fn scratch_paint(&self, Parameters(a): Parameters<ScratchPaintArgs>) -> ToolResult {
        self.scratch_paint_impl(a)
    }

    #[tool(
        description = "Read colours from the scratch pad at pad pixels [[x, y], ...]: returns {\"colors\": [\"#rrggbb\", ...]} (null outside the pad). Use them as brush.color on the picture."
    )]
    fn scratch_pick(&self, Parameters(a): Parameters<ScratchPickArgs>) -> ToolResult {
        self.scratch_pick_impl(a)
    }

    #[tool(
        description = "Move a layer or folder into the folder `parent` (omit / null = top level) at position `index` among its new siblings, counted after the move (0 = bottom; the number of layers there, counting this one, also means on top). Easier: to \"top\" / \"bottom\" (of `parent`, or of the folder it is in), or above / below another layer. Reorders within a folder, moves into folders and out of them; a folder cannot be moved into itself."
    )]
    fn move_layer(&self, Parameters(a): Parameters<MoveLayerArgs>) -> ToolResult {
        let given = [
            a.index.is_some(),
            a.to.is_some(),
            a.above.is_some(),
            a.below.is_some(),
        ];
        if given.iter().filter(|&&g| g).count() != 1 {
            return tool_error("give exactly one of index, to, above and below");
        }
        let (parent, index) = match (a.index, a.to, a.above.or(a.below)) {
            (Some(i), _, _) => (a.parent, i),
            (None, Some(place), _) => {
                let ed = self.lock();
                let infos = ed.document().layer_infos();
                let Some(me) = infos.iter().find(|l| l.id == a.layer) else {
                    return tool_error(format!("no layer {}", a.layer));
                };
                let parent = a.parent.or(me.parent);
                // siblings there once the layer has left its place
                let n = infos
                    .iter()
                    .filter(|l| l.parent == parent && l.id != a.layer)
                    .count();
                (parent, if place == MovePlace::Top { n } else { 0 })
            }
            (None, None, Some(other)) => {
                if other == a.layer {
                    return tool_error("a layer cannot move above or below itself");
                }
                let ed = self.lock();
                let infos = ed.document().layer_infos();
                let Some(o) = infos.iter().find(|l| l.id == other) else {
                    return tool_error(format!("no layer {other}"));
                };
                let parent = o.parent;
                let pos = infos
                    .iter()
                    .filter(|l| l.parent == parent && l.id != a.layer)
                    .position(|l| l.id == other)
                    .unwrap_or(0);
                (parent, if a.above.is_some() { pos + 1 } else { pos })
            }
            _ => unreachable!("one of them was given"),
        };
        self.run(Command::MoveLayer {
            layer: a.layer,
            parent,
            index,
        })
    }

    #[tool(
        description = "Put sibling layers (all in the same folder, or all at the top level) into a new folder, placed where the topmost of them was; their order is kept. Returns the folder's id."
    )]
    fn group_layers(&self, Parameters(a): Parameters<GroupArgs>) -> ToolResult {
        self.run(Command::GroupLayers {
            layers: a.layers,
            name: a.name,
        })
    }

    #[tool(
        description = "Remove a folder but keep its layers, in its place and in order (the folder's own opacity, blend mode and mask are dropped)."
    )]
    fn ungroup(&self, Parameters(a): Parameters<FolderArg>) -> ToolResult {
        self.run(Command::Ungroup { folder: a.folder })
    }

    #[tool(
        description = "Merge a folder into one raster layer (same id, name, opacity, blend mode, visibility, clipping and mask), showing its visible layers as they look inside the folder."
    )]
    fn merge_folder(&self, Parameters(a): Parameters<FolderArg>) -> ToolResult {
        self.run(Command::MergeFolder { folder: a.folder })
    }

    #[tool(
        description = "Layer masks: a mask says how much of a layer (or folder) is hidden. action: \"add\" (init: \"reveal_all\" default, \"hide_all\", or \"from_selection\" = the selection stays visible), \"delete\", \"apply\" (bake into the pixels and remove; raster layers only), \"invert\", \"enable\", \"disable\". Paint on a mask with draw_stroke / fill_layer / clear_layer and target \"mask\"."
    )]
    fn layer_mask(&self, Parameters(a): Parameters<MaskArgs>) -> ToolResult {
        let layer = a.layer;
        self.run(match a.action {
            MaskAction::Add => Command::AddMask {
                layer,
                init: a.init,
            },
            MaskAction::Delete => Command::DeleteMask { layer },
            MaskAction::Apply => Command::ApplyMask { layer },
            MaskAction::Invert => Command::InvertMask { layer },
            MaskAction::Enable => Command::SetMaskEnabled {
                layer,
                enabled: true,
            },
            MaskAction::Disable => Command::SetMaskEnabled {
                layer,
                enabled: false,
            },
        })
    }

    #[tool(
        description = "Look at a layer's mask: a grayscale PNG over the whole canvas, white = visible, black = hidden, scaled to max_size, plus whether it is enabled."
    )]
    fn get_layer_mask(&self, Parameters(a): Parameters<GetMaskArgs>) -> ToolResult {
        self.get_layer_mask_impl(a)
    }

    #[tool(
        description = "Draw one brush stroke along a path of points on a layer, with sumi's brush engine. Use add_perspective_ruler to create a guide layer. Each point accepts x, y, optional pressure and optional tip_angle in clockwise degrees from canvas +X (0 right, 90 down). Set shape.bristle.direction to 2 or scatter.angle_control to \"direction\" to follow the pen tip. Omit tip_angle to replay legacy placement. Points are joined with straight segments by default. Set brush.details.curve_interpolation to interpolate a cubic through the samples. Optional stabilizer (0..15 or S-1..S-7 as a string) smooths input first; 0 disables interpolation. brush.tool picks the tool: \"pencil\" (default) and \"airbrush\" lay plain paint: one pass reaches brush.density, and going back over the same spot within the stroke keeps darkening it (a single point gives only a faint dab - draw a path); \"brush\", \"watercolor\" and \"marker\" mix with the paint already on the layer (blending, dilution, persistence; below blur_pressure they only smear, watercolor also blurs); \"eraser\" erases; \"effect_pen\" lays the stroke like a layer of its own in brush.blend mode (multiply, screen, overlay…); \"binary\" / \"pixel_pen\" / \"binary_eraser\" paint or erase without antialiasing (pixel art, hard line art); \"scatter\" strews copies of a picture (the 星 star pattern by default; brush.scatter.shape from list_assets kind \"scatter\" picks another). brush.shape {\"kind\":\"bristle\",\"name\":...} paints with bristle tufts. Use brush.details.image_shape with scatter.shape (brshape asset) for ordinary picture tips. Scatter angles are radians, jitter/spacing/scaling are fractions and count is 1..20. For pixel_pen, details.pixel_opacity (0..255, default 255) is the source alpha, distinct from coverage. Use pick_color with layer, then use pixel_pen_color when present and pass pixel_pen_opacity as details.pixel_opacity. details.layer_argb selects this picker in the window. scatter.high_quality enables area-filtered reduction. details.background supplies the second jitter color. Brush details.size_sensitivity, density_sensitivity, blend_sensitivity and blur_sensitivity are 0..200 (100 linear). blur_width_by_pressure turns on the blur-width channel. flatten reduces ripple on hard round tips. details.invert_texture/invert_blot and their _transparent switches reverse grain. details.blur_width is 0..0.5, smudge_color and smudge_uncolor are fractions; set smudge_coloring to add foreground paint. brush.base reuses a name from the call's optional brushes map, then saved brush presets; sibling fields override and nested objects replace as a whole. Without base, omitted fields use the selected tool preset. An empty brush is a 1 px black pencil. Pressure (0..=1) changes size and/or density according to the brush settings. While a selection exists the stroke only changes selected pixels (partly selected ones partly). target \"mask\" paints on the layer's mask instead: dark colors hide, light colors reveal, the eraser reveals (ordinary and mixing tools lay plain coverage there). Folders have no pixels: paint on a layer inside, or on the folder's mask. \"blur\" and \"smudge\" change existing paint. Both default to 50 px. In sumi, density controls effect strength (blur 1.0, smudge 0.9). The mask target refuses both. target \"selection\" paints the selection instead (like the selection pen; the eraser removes from it), ignoring the layer and its locks. When omitted, symmetry follows the active symmetry ruler layer. An explicit symmetry applies only to this stroke and overrides the layer: {\"kind\":\"line\",\"center\":[x,y],\"angle\":radians} mirrors across a line, {\"kind\":\"point\",\"center\":[x,y],\"angle\":radians,\"divisions\":1..20,\"mirror\":bool} makes rotational copies (mirror doubles them). preview \"auto\" returns a picture of the result in the same reply; small areas enlarge by a whole-number factor (2x, 3x, up to 8x) using nearest neighbour only while the result fits preview_size, with the factor in preview.scale."
    )]
    fn draw_stroke(&self, Parameters(a): Parameters<StrokeArgs>) -> ToolResult {
        use sumi_core::stabilizer::{Level, StrokeInput};
        let brush: sumi_core::BrushParams = {
            let presets = self.user_presets.lock().unwrap_or_else(|e| e.into_inner());
            match crate::brushes::resolve_brush(
                a.brush.0,
                &a.brushes,
                &presets,
                self.window.as_deref(),
            )
            .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
            {
                Ok(brush) => brush,
                Err(e) => return tool_error(e),
            }
        };
        let points = if a.stabilizer.is_some() || brush.details.curve_interpolation {
            let level = match a.stabilizer.as_deref().map(str::parse::<Level>).transpose() {
                Ok(level) => level.unwrap_or(Level::Plain(1)),
                Err(error) => return tool_error(error),
            };
            let mut input = StrokeInput::new(level, brush.details.curve_interpolation);
            const MAX_SAMPLES: usize = 1_000_000;
            let mut points: Vec<_> = a
                .points
                .into_iter()
                .flat_map(|p| input.push(p))
                .take(MAX_SAMPLES + 1)
                .collect();
            if points.len() <= MAX_SAMPLES {
                points.extend(input.finish());
            }
            if points.len() > MAX_SAMPLES {
                return tool_error("interpolated stroke exceeds one million samples");
            }
            points
        } else {
            a.points
        };
        let result = self.run_look(
            Command::Stroke {
                layer: a.layer,
                brush,
                points,
                target: a.target,
                symmetry: a.symmetry,
            },
            &a.look,
        );
        let drawn = u32::from(succeeded(&result));
        self.note_strokes(drawn, result)
    }

    #[tool(
        description = "Fill a layer with a color: the whole canvas area, or only the selected part when there is a selection (partly selected pixels are filled partly). target \"mask\": fill the layer's mask instead (black hides, white reveals, gray hides partly)."
    )]
    fn fill_layer(&self, Parameters(a): Parameters<FillArgs>) -> ToolResult {
        self.run_look(
            Command::Fill {
                layer: a.layer,
                color: a.color,
                opacity: a.opacity.unwrap_or(1.0),
                target: a.target,
            },
            &a.look,
        )
    }

    #[tool(
        description = "Adjust hue, saturation and lightness on a raster layer, preserving alpha. Respects selection and locks; one undo step."
    )]
    fn adjust_hue_saturation(
        &self,
        Parameters(a): Parameters<AdjustHueSaturationArgs>,
    ) -> ToolResult {
        self.run(Command::AdjustHueSaturation {
            layer: a.layer,
            hue: a.hue,
            saturation: a.saturation,
            lightness: a.lightness,
            colorize: a.colorize,
        })
    }

    #[tool(
        description = "Adjust brightness, contrast and color intensity on a raster layer, preserving alpha. Respects selection and locks; one undo step."
    )]
    fn adjust_brightness_contrast(
        &self,
        Parameters(a): Parameters<AdjustBrightnessContrastArgs>,
    ) -> ToolResult {
        self.run(Command::AdjustBrightnessContrast {
            layer: a.layer,
            brightness: a.brightness,
            contrast: a.contrast,
            saturation: a.saturation,
        })
    }

    #[tool(
        description = "Gaussian blur a raster layer (radius = sigma, 0.1..=1000; large radii can be slow; the canvas edge is repeated outwards, tiles are seamless). With a selection only selected pixels change, and only selected pixels are averaged (a selected sky does not pick up the window frame next to it); sample_outside=true includes colors outside the selection. To preview a soft edge, run feather_selection then gaussian_blur in apply_commands with dry_run=true and preview=\"auto\". Respects locks; one undo step."
    )]
    fn gaussian_blur(&self, Parameters(a): Parameters<GaussianBlurArgs>) -> ToolResult {
        self.run(Command::GaussianBlur {
            layer: a.layer,
            radius: a.radius,
            sample_outside: a.sample_outside,
        })
    }

    #[tool(
        description = "Convert Luminance to Opacity: every pixel turns black and loses as much opacity as its luminance (0.299 R + 0.587 G + 0.114 B), so white becomes transparent and dark lines stay. Use it on scanned or white-background line art before coloring underneath. Selection limits it; respects locks; one undo step."
    )]
    fn luminance_to_opacity(
        &self,
        Parameters(a): Parameters<LuminanceToOpacityArgs>,
    ) -> ToolResult {
        self.run(Command::LuminanceToOpacity { layer: a.layer })
    }

    #[tool(
        description = "List available assets (materials) and groups. Choose paper, texture, shape (blotmap), brush_shape (picture tip), bristle or scatter. Returns names, folders and groups with member names. An empty group name means ungrouped. Use the asset name directly in brushes or set_paper."
    )]
    fn list_assets(&self, Parameters(a): Parameters<ListAssetsArgs>) -> ToolResult {
        use sumi_core::texture;
        let kind = match asset_kind(&a.kind) {
            Ok(kind) => kind,
            Err(e) => return tool_error(e),
        };
        let (groups, warnings) = texture::groups_with_warnings(kind);
        ok_json(json!({
            "names": texture::names(kind),
            "folders": texture::roots(),
            "groups": groups,
            "warnings": warnings,
        }))
    }

    #[tool(
        description = "Create a named material (a BMP in the material format) from the painted pixels of one layer in the configured asset directory. Uses the selection bounds and mask when selected, otherwise the painted bounds. Writes a new BMP without overwriting. The 2024 reader accepts indexed textures, blotmaps and picture stamps up to 1024 pixels per side. Bristles require a 63x63 definition. Returns the path and usable asset name."
    )]
    fn create_asset_from_layer(&self, Parameters(a): Parameters<CreateAssetArgs>) -> ToolResult {
        use sumi_core::texture;
        let kind = match asset_kind(&a.kind) {
            Ok(kind) => kind,
            Err(e) => return tool_error(e),
        };
        let ed = self.lock();
        let doc = ed.document();
        match texture::create_from_layer(
            doc,
            a.layer,
            kind,
            a.mode.unwrap_or_else(|| kind.default_image_type()),
            &a.name,
        ) {
            Ok(path) => ok_json(
                json!({"name": path.file_stem().and_then(|s| s.to_str()), "kind": a.kind, "path": path}),
            ),
            Err(e) => tool_error(e.to_string()),
        }
    }

    #[tool(
        description = "Test 1..=3 brushes on disposable cards, side by side in input order, without changing the current document, selection or undo/redo history. Set background for paper (default white), brushes[].color for ink (both #rrggbb), and bands to 2..=8 colors (#rrggbb) for vertical strips of real paint under all rows. Rows: pressure 0 -> 1 -> 0; one full-pressure S curve; left-to-right stroke across the bands (blue/gold by default) on the same layer to show mixing; a straight stroke painted twice for build-up. Card size follows the largest brush (bounded at 4096x6144); max_size is 16..=2048, default 768. Returns JSON with 1-based panel order, card/image sizes, effective settings and inactive-setting notes, plus one PNG. For scatter, set scatter.shape to a name from list_assets kind \"scatter\". Missing or unreadable assets and invalid brushes return an error naming the brush."
    )]
    fn preview_brush(&self, Parameters(a): Parameters<PreviewBrushArgs>) -> ToolResult {
        crate::brush_lab::preview(a)
    }

    #[tool(
        description = "List built-in asset-free brush presets with Chinese name/use, version and complete brush JSON. Paste a preset's brush into draw_stroke or preview_brush; size and color can be changed. All presets use round dabs and need no material files."
    )]
    fn list_brush_presets(&self) -> ToolResult {
        let mut v = crate::presets::list();
        let saved = self
            .user_presets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .json();
        v["saved"] = json!(saved);
        ok_json(v)
    }

    #[tool(
        description = "Save a brush you tuned under a name, to reuse it later (list_brush_presets lists it under \"saved\" with its complete settings; the sumi-mcp program keeps saved presets in a file, so they outlive the session). Same name replaces; omit brush to delete it."
    )]
    fn save_brush_preset(&self, Parameters(a): Parameters<SaveBrushPresetArgs>) -> ToolResult {
        let name = a.name.trim().to_string();
        if name.is_empty() {
            return tool_error("give a name");
        }
        if a.brush.is_some() && crate::brushes::is_window_base(&name) {
            return tool_error(format!(
                "{name:?} is reserved for the window's brushes; choose another preset name"
            ));
        }
        if crate::presets::all().iter().any(|p| p.name == name) {
            return tool_error(format!(
                "{name:?} is a built-in preset name: choose another"
            ));
        }
        let mut presets = self.user_presets.lock().unwrap_or_else(|e| e.into_inner());
        let Some(brush) = a.brush else {
            return match presets.change(&name, None) {
                Ok(()) => ok_json(json!({ "deleted": name })),
                Err(e) => tool_error(e),
            };
        };
        let brush: sumi_core::BrushParams = match serde_json::from_value(brush) {
            Ok(b) => b,
            Err(e) => return tool_error(format!("brush: {e}")),
        };
        if let Err(e) = brush.validate() {
            return tool_error(e);
        }
        match presets.change(&name, Some((a.usage.unwrap_or_default(), brush.clone()))) {
            Ok(()) => ok_json(json!({
                "saved": name,
                "brush": crate::presets::complete_brush(&brush),
                "kept_in": presets.file.as_ref().map(|f| f.display().to_string()),
            })),
            Err(e) => tool_error(e),
        }
    }

    #[tool(
        description = "Show one paper texture (list_assets kind \"paper\") at several strengths side by side, 1:1, on swatches of paint, to choose set_paper's strength by eye. Uses its own scratch document; nothing in the picture changes."
    )]
    fn preview_paper(&self, Parameters(a): Parameters<PreviewPaperArgs>) -> ToolResult {
        crate::paper_lab::preview_paper(a)
    }

    #[tool(
        description = "Set a raster layer's 特殊效果 (one per layer): \"water_fringe\" makes paint thicker along the edge of the painted area like watercolor (width 1..=15, strength 0..=100), \"binary_color\" makes every channel full or empty by threshold 0..=100, \"none\" removes it. One undo step."
    )]
    fn set_layer_effect(&self, Parameters(a): Parameters<SetLayerEffectArgs>) -> ToolResult {
        let (fringe, binary) = match a.effect.as_str() {
            "none" => (None, None),
            "water_fringe" => (
                Some(sumi_core::layer::Fringe {
                    kind: "watr".into(),
                    width: a.width.unwrap_or(2),
                    strength: a.strength.unwrap_or(100),
                }),
                None,
            ),
            "binary_color" => (
                None,
                Some(sumi_core::layer::BinaryColor {
                    threshold: a.threshold.unwrap_or(50),
                    extra: 0,
                }),
            ),
            other => {
                return tool_error(format!(
                    "effect must be \"none\", \"water_fringe\" or \"binary_color\", got {other:?}"
                ));
            }
        };
        self.run(Command::SetLayerEffect {
            layer: a.layer,
            fringe,
            binary,
        })
    }

    #[tool(
        description = "Add an editable text layer at x/y. Font defaults to Microsoft YaHei, size 24, color black. Returns its layer id. Brushes require rasterize_layer first."
    )]
    fn add_text(&self, Parameters(a): Parameters<AddTextArgs>) -> ToolResult {
        self.run(Command::AddTextLayer {
            name: a.name,
            above: a.above,
            parent: a.parent,
            x: a.x,
            y: a.y,
            text: a.text,
            font: a.font.unwrap_or_else(|| "Microsoft YaHei".into()),
            size: a.size.unwrap_or(24.0),
            color: a.color.unwrap_or(sumi_core::Color::BLACK),
            bold: a.bold.unwrap_or(false),
            italic: a.italic.unwrap_or(false),
            vertical: a.vertical.unwrap_or(false),
        })
    }

    #[tool(
        description = "Edit a text layer. Optional runs replaces all styled runs and cannot be combined with text/font/size/color/bold/italic; vertical and x/y are allowed with runs. Empty runs are removed and adjacent identical styles merged. Without runs, text/attribute changes (including vertical) flatten into one run; omitted fields stay. One undo step."
    )]
    fn set_text(&self, Parameters(a): Parameters<SetTextArgs>) -> ToolResult {
        self.run(Command::SetText {
            layer: a.layer,
            runs: a.runs,
            text: a.text,
            font: a.font,
            size: a.size,
            color: a.color,
            bold: a.bold,
            italic: a.italic,
            vertical: a.vertical,
            hinted: a.hinted,
            x: a.x,
            y: a.y,
        })
    }

    #[tool(description = "List installed font family names available for text layers.")]
    fn list_fonts(&self) -> ToolResult {
        ok_json(json!({ "fonts": sumi_core::text::system_fonts() }))
    }

    #[tool(
        description = "Read a text layer's origin, runs (text and font attributes), vertical and hinted flags, matrix and bounds."
    )]
    fn get_text(&self, Parameters(a): Parameters<PenLayerArgs>) -> ToolResult {
        let ed = self.lock();
        let layer = match ed.document().layer(a.layer) {
            Ok(l) => l,
            Err(e) => return tool_error(e),
        };
        match &layer.text {
            Some(t) => ok_json(
                json!({ "layer": a.layer, "origin": t.origin, "runs": t.runs,
                "vertical": t.vertical, "hinted": t.hinted(), "matrix": t.matrix, "bounds": sumi_core::text::bounds(t) }),
            ),
            None => tool_error(format!("layer {} is not a text layer", a.layer)),
        }
    }

    #[tool(
        description = "Add a 钢笔图层 (pen / linework layer): its lines stay editable vectors — draw them with pen_stroke or pen_path, read them with get_pen_paths, change them with edit_pen_paths. Brushes, fills and filters do not work on it. Clean line art (inking) is easiest here: draw a sketch on a raster layer, then ink with pen_path on a pen layer above it."
    )]
    fn add_pen_layer(&self, Parameters(a): Parameters<AddPenLayerArgs>) -> ToolResult {
        self.run(Command::AddPenLayer {
            name: a.name,
            above: a.above,
            parent: a.parent,
        })
    }

    #[tool(
        description = "Add a 形状图层 (shape layer): filled vector figures added with add_figure; get_pen_paths lists them and edit_pen_paths deletes, moves or recolors them (action style with color). Brushes do not work on it."
    )]
    fn add_shape_layer(&self, Parameters(a): Parameters<AddPenLayerArgs>) -> ToolResult {
        self.run(Command::AddShapeLayer {
            name: a.name,
            above: a.above,
            parent: a.parent,
        })
    }

    #[tool(
        description = "Add a filled figure to a shape layer (the 形状 tool): rectangle, ellipse or triangle in the box rect = [x0, y0, x1, y1]. Returns the path id. One undo step."
    )]
    fn add_figure(&self, Parameters(a): Parameters<AddFigureArgs>) -> ToolResult {
        self.run(Command::AddFigure {
            symmetry: None,
            layer: a.layer,
            kind: a.kind,
            rect: a.rect,
            color: a.color.unwrap_or(sumi_core::Color::BLACK),
        })
    }

    #[tool(
        description = "Draw a line on a pen layer from a pen stroke: the points (with pressure) become a smooth curve with few nodes and sharp corners kept, as when the pen lifts. curve accepts normal, bezier (free cubic handles), or ver1. A stroke shorter than the tolerance becomes a dot. Returns the new path id. One undo step."
    )]
    fn pen_stroke(&self, Parameters(a): Parameters<PenStrokeArgs>) -> ToolResult {
        let result = self.run_look(
            Command::PenStroke {
                symmetry: a.symmetry,
                layer: a.layer,
                points: a.points,
                style: a.style,
                tolerance: a.tolerance.unwrap_or(1.0),
                pressure_points: true,
                curve: a.curve,
                trim_hooks: true,
            },
            &a.look,
        );
        let drawn = u32::from(succeeded(&result));
        self.note_strokes(drawn, result)
    }

    #[tool(
        description = "Draw a line on a pen layer through given nodes: a smooth curve through them (the 曲线 tool), corners at nodes with sharp=true (all sharp = a polyline). Optional handle_in/handle_out are absolute canvas coordinates and select Bézier. curve accepts normal, bezier, or ver1. Per-node pressure sets the width there (taper the ends with pressure ~0.2). closed=true joins the last node to the first. Returns the new path id. One undo step."
    )]
    fn pen_path(&self, Parameters(a): Parameters<PenPathArgs>) -> ToolResult {
        let result = self.run_look(
            Command::PenPath {
                symmetry: a.symmetry,
                layer: a.layer,
                nodes: a.nodes,
                closed: a.closed,
                style: a.style,
                curve: a.curve,
            },
            &a.look,
        );
        let drawn = u32::from(succeeded(&result));
        self.note_strokes(drawn, result)
    }

    #[tool(
        description = "List the lines of a pen or shape layer, bottom to top: id, color, width (size), closed, nodes (x, y, pressure, sharp, pressure_points) and bounds."
    )]
    fn get_pen_paths(&self, Parameters(a): Parameters<PenLayerArgs>) -> ToolResult {
        let ed = self.lock();
        let layer = match ed.document().layer(a.layer) {
            Ok(l) => l,
            Err(e) => return tool_error(e),
        };
        match &layer.linework {
            Some(w) => ok_json(json!({ "layer": a.layer, "paths": w.paths() })),
            None => tool_error(format!("layer {} is not a pen or shape layer", a.layer)),
        }
    }

    #[tool(
        description = "Change pen lines. Use action pressure with one path, the native node ID from get_pen_paths, and an edit (op set/insert/move/delete). Set accepts channel width (0..5) or density (0..1) and value; omit point to edit the node, or pass the pressure point ID. Insert and move take at as segment arc fraction. Use action geometry with a geometry operation to duplicate, connect, transform selected nodes, toggle deformation anchors, or constrain Bezier handles. Node indices start at zero. Other actions: \"delete\" removes paths; \"erase\" rubs out along points with radius like the 修正液 tool (extent touched / intersection / whole; scope current / group / all, intersection_source defaults to scope; paths may be empty); \"style\" sets color, size (width), density, hardness or binary of paths; \"move\" moves paths by dx, dy; \"set_nodes\" replaces the nodes of one path (from get_pen_paths, edited) and can open/close it. One undo step."
    )]
    fn edit_pen_paths(&self, Parameters(a): Parameters<EditPenArgs>) -> ToolResult {
        self.edit_pen_paths_impl(a)
    }

    #[tool(
        description = "Turn a text, pen or shape layer into an ordinary raster layer with the same pixels (栅格化), so brushes and filters work on it. One undo step."
    )]
    fn rasterize_layer(&self, Parameters(a): Parameters<PenLayerArgs>) -> ToolResult {
        self.run(Command::RasterizeLayer { layer: a.layer })
    }

    #[tool(
        description = "Set a layer's 纸张质感 (paper texture, from list_assets kind \"paper\"): paint thickens where the texture is dark and thins where it is light, like painting on rough paper. Omit name to remove it. One undo step."
    )]
    fn set_paper(&self, Parameters(a): Parameters<SetPaperArgs>) -> ToolResult {
        self.run(Command::SetPaper {
            layer: a.layer,
            paper: a.name.map(|name| sumi_core::layer::PaperTexture {
                name,
                strength: a.strength.unwrap_or(100),
                scale: a.scale.unwrap_or(100),
                flag: u16::from(a.apply_to_lines),
            }),
        })
    }

    #[tool(
        description = "Layer stroke (描边): draw a band of color along the edge of the layer's opaque area (alpha >= 0.5), inside it, centered on it or outside it (outside bands go under the existing paint, so its anti-aliased edge is kept). Good for sticker-style white borders or outlining line art. Selection limits it; respects locks; one undo step."
    )]
    fn outline(&self, Parameters(a): Parameters<OutlineArgs>) -> ToolResult {
        self.run(Command::Outline {
            layer: a.layer,
            color: a.color,
            width: a.width,
            position: a.position.unwrap_or(sumi_core::outline::Position::Inside),
            canvas_border: a.canvas_border,
        })
    }

    #[tool(
        description = "Paint a linear gradient over a raster layer with normal blending. Omit end for color-to-transparent; reverse swaps ends, s_curve uses smoothstep. Respects selection and locks; one undo step."
    )]
    fn gradient(&self, Parameters(a): Parameters<GradientArgs>) -> ToolResult {
        self.run_look(
            Command::Gradient {
                circular: false,
                layer: a.layer,
                from: a.from,
                to: a.to,
                start: a.start,
                end: a.end,
                reverse: a.reverse,
                s_curve: a.s_curve,
                opacity: a.opacity,
            },
            &a.look,
        )
    }

    #[tool(
        description = "Erase everything on a layer, or only the selected part when there is a selection. target \"mask\": reveal everything the mask hides (or the selected part)."
    )]
    fn clear_layer(&self, Parameters(a): Parameters<ClearArgs>) -> ToolResult {
        self.run(Command::Clear {
            layer: a.layer,
            target: a.target,
        })
    }

    #[tool(
        description = "Make a selection, as with the selection tools. Once something is selected, draw_stroke, fill_layer and clear_layer only change selected pixels, and the move/transform tools only move the selected part. shape: \"rect\" (rect: [x0, y0, x1, y1]), \"ellipse\" (inscribed in rect, antialias true by default; false gives a hard edge), \"polygon\" (lasso; points: [[x, y], ...], antialias), \"wand\" (magic wand at x, y: the connected area of similar color; compares `layer` if given, else all visible layers merged; tolerance 0..=255, gap, expand), \"layer_opacity\" (select by a layer's opacity), \"all\". combine: replace (default), add, subtract, intersect. Coordinates are canvas pixels from the top-left. Returns the new selection bounds [x0, y0, x1, y1] (x1/y1 exclusive), or null when nothing is selected."
    )]
    fn select(&self, Parameters(a): Parameters<SelectArgs>) -> ToolResult {
        match select_command(a) {
            Ok(cmd) => self.run_with_selection(cmd),
            Err(e) => tool_error(e),
        }
    }

    #[tool(
        description = "Change the current selection: \"deselect\" (select nothing; painting works everywhere again), \"invert\", \"grow\" or \"shrink\" by `pixels` (1..=100; corners are cut at 45 degrees), \"feather\" by `radius` (0.1..=100: softens the edge so that fills, blurs and adjustments inside the selection fade out instead of ending at a hard line; do it before gaussian_blur on a cut-out area to avoid a visible seam). Returns the new selection bounds."
    )]
    fn modify_selection(&self, Parameters(a): Parameters<ModifySelectionArgs>) -> ToolResult {
        let cmd = match a.action {
            SelectionAction::Deselect => Command::Deselect,
            SelectionAction::Invert => Command::InvertSelection,
            SelectionAction::Grow | SelectionAction::Shrink => match a.pixels {
                Some(pixels) => Command::GrowSelection {
                    pixels,
                    grow: a.action == SelectionAction::Grow,
                },
                None => return tool_error("grow and shrink need `pixels`"),
            },
            SelectionAction::Feather => match a.radius {
                Some(radius) => Command::FeatherSelection { radius },
                None => return tool_error("feather needs `radius`"),
            },
        };
        self.run_with_selection(cmd)
    }

    #[tool(
        description = "The current selection: whether anything is selected and its bounds [x0, y0, x1, y1] in canvas pixels (x1/y1 exclusive). With image: true also returns a grayscale PNG of the selection mask over the whole canvas (white = selected, gray = partly, black = not), scaled to max_size."
    )]
    fn get_selection(&self, Parameters(a): Parameters<GetSelectionArgs>) -> ToolResult {
        self.get_selection_impl(a)
    }

    #[tool(
        description = "Move a layer by whole pixels (dx right, dy down). Pen and shape layers move as editable paths. On raster layers with a selection only the selected part moves (cut out and laid over the rest) and the selection moves with it. Pixels moved off the canvas are kept and can be moved back."
    )]
    fn move_pixels(&self, Parameters(a): Parameters<MovePixelsArgs>) -> ToolResult {
        self.run_with_selection(Command::MovePixels {
            layer: a.layer,
            dx: a.dx,
            dy: a.dy,
        })
    }

    #[tool(
        description = "Scale, rotate and/or move a layer. Pen and shape layers transform their editable paths or the subset of anchors in nodes; keep_line_width preserves ink width. On raster layers the selection limits the operation and follows the pixels. Give scale_x / scale_y / rotate_degrees (positive = clockwise) / translate_x / translate_y, applied in that order around `center` (default: middle of the selection bounds, or of the layer's painted area) - or a raw `matrix`. mode picks the resampling (nearest keeps hard pixel edges). Source or result areas larger than 8192x8192 px are refused."
    )]
    fn transform_layer(&self, Parameters(a): Parameters<TransformArgs>) -> ToolResult {
        self.run_with_selection(Command::TransformLayer {
            layer: a.layer,
            matrix: a.matrix,
            scale_x: a.scale_x,
            scale_y: a.scale_y,
            rotate_degrees: a.rotate_degrees,
            translate_x: a.translate_x,
            translate_y: a.translate_y,
            center: a.center,
            nodes: a.nodes,
            keep_line_width: a.keep_line_width,
            mode: a.mode,
        })
    }

    #[tool(
        description = "Free deform / perspective: stretch a rectangle of the layer (default: the selection bounds, or the painted area) onto any four corners [top-left, top-right, bottom-right, bottom-left] given as [x, y] canvas points. perspective 0 = bilinear (default), 1 = true perspective. Only the selected part moves when there is a selection."
    )]
    fn warp_layer(&self, Parameters(a): Parameters<WarpArgs>) -> ToolResult {
        self.run_with_selection(Command::WarpLayer {
            layer: a.layer,
            corners: a.corners,
            perspective: a.perspective,
            source_rect: a.source_rect,
            mode: a.mode,
        })
    }

    #[tool(
        description = "Grid warp (lattice / mesh transform): a cols x rows grid is laid over a rectangle of the layer (default: the selection bounds, or the painted area); move some of its nodes by (dx, dy) and the image bends with them. Nodes are numbered col 0..=cols from the left, row 0..=rows from the top. Only the selected part moves when there is a selection."
    )]
    fn grid_warp_layer(&self, Parameters(a): Parameters<GridWarpArgs>) -> ToolResult {
        self.grid_warp_layer_impl(a)
    }

    #[tool(
        description = "Flip a layer horizontally / vertically within the canvas, or rotate it 90 degrees around the middle of its painted area. With a selection only the selected part changes, within the selection bounds."
    )]
    fn flip_rotate_layer(&self, Parameters(a): Parameters<FlipRotateLayerArgs>) -> ToolResult {
        let layer = a.layer;
        self.run_with_selection(match a.action {
            FlipRotate::FlipHorizontal => Command::FlipLayer {
                layer,
                horizontal: true,
            },
            FlipRotate::FlipVertical => Command::FlipLayer {
                layer,
                horizontal: false,
            },
            FlipRotate::RotateCw => Command::RotateLayer90 {
                layer,
                clockwise: true,
            },
            FlipRotate::RotateCcw => Command::RotateLayer90 {
                layer,
                clockwise: false,
            },
        })
    }

    #[tool(
        description = "Change the canvas in one undo step: set_effect_color changes the document-wide layer effect color (normal, vivid, deep, multiply or ver1). set_print edits dpi and display units without changing pixels or selection. Geometry actions transform all layers and remove the selection: trim (crop to selection bounds), flip_horizontal, flip_vertical, rotate_cw / rotate_ccw (90 degrees, width and height swap), resize (new width/height without scaling; anchor says which part stays, default center; what falls outside is cut off), extend (signed pixel amounts left/top/right/bottom, omitted sides stay fixed, positive adds space and negative crops; also available as resize with edge arguments), resample (scale the picture to width/height with `mode`). Text mirrors with a flip. Unsupported foreign vector data prevents geometry changes. For resize/resample, width and height use the supplied unit (pixels by default) at the requested or current dpi. Returns the new document info."
    )]
    fn change_canvas(&self, Parameters(a): Parameters<ChangeCanvasArgs>) -> ToolResult {
        let mut ed = self.lock();
        let cmd = match a.command(ed.document()) {
            Ok(cmd) => cmd,
            Err(e) => return tool_error(e),
        };
        match ed.apply(cmd) {
            Ok(_) => ok_json(Self::info_json(&ed)),
            Err(e) => tool_error(e),
        }
    }

    #[tool(
        description = "Apply several commands in one call. Optional brushes maps names to brush objects; stroke brush {\"base\":\"name\", ...overrides} looks there first, then in saved presets. Nested objects replace as a whole. Keep one call to one part of the picture (one eye, the jaw line, one lock of hair) and look between calls (preview \"auto\" returns a picture of the result in the same reply; small areas enlarge by a whole-number factor (2x, 3x, up to 8x) using nearest neighbour only while the result fits preview_size, with the factor in preview.scale) - do not batch a whole picture. The whole call is ONE undo batch by default (undo \"each\" makes every command its own batch); it stops at the first error and reports how many succeeded, keeping them or, with on_error \"rollback\", undoing them again. op = add_layer {name, above, parent}, add_folder {name, above, parent, pass_through}, delete_layer, set_layer {..., pass_through, locks, selection_source}, move_layer {layer, parent, index}, group_layers {layers, name}, ungroup {folder}, merge_folder {folder}, duplicate_layer {layer}, merge_down {layer, keep_upper}, merge_visible, flatten, stroke {layer, brush, points, target} (points accept optional tip_angle in clockwise canvas degrees from +X), fill {layer, color, opacity, target}, bucket_fill {layer, x, y, color, source, tolerance, gap, expand, omissions, opacity}, clear {layer, target} (target \"pixels\" or \"mask\"); masks: add_mask {layer, init}, delete_mask, apply_mask, invert_mask {layer}, set_mask_enabled {layer, enabled}; selection: select_rect {x0, y0, x1, y1, combine}, select_ellipse {x0, y0, x1, y1, combine, antialias}, select_polygon {points, combine, antialias}, select_wand {x, y, source: {\"layer\": id} or \"flattened\", tolerance, gap, expand, omissions, combine}, select_all, deselect, invert_selection, grow_selection {pixels, grow}, select_from_layer_opacity {layer, combine}; moving pixels: move_pixels {layer, dx, dy}, transform_layer {layer, matrix or scale_x, scale_y, rotate_degrees, translate_x, translate_y, center; mode}, warp_layer {layer, corners, perspective, source_rect, mode}, grid_warp_layer {layer, grid: {src, cols, rows, points, kind, blend}, mode}, flip_layer {layer, horizontal}, rotate_layer_90 {layer, clockwise}; canvas: flip_canvas {horizontal}, rotate_canvas_90 {clockwise}, resize_canvas {width, height, anchor}, extend_canvas {left, top, right, bottom}, resample_canvas {width, height, mode}, trim_canvas, set_canvas_print {print: {dpi, unit, dpi_unit}, size?}."
    )]
    fn apply_commands(&self, Parameters(a): Parameters<ApplyCommandsArgs>) -> ToolResult {
        if let Err(e) = a.look.check(None) {
            return tool_error(e);
        }
        let commands = {
            let presets = self.user_presets.lock().unwrap_or_else(|e| e.into_inner());
            match crate::brushes::resolve_commands(
                a.commands,
                &a.brushes,
                &presets,
                self.window.as_deref(),
            ) {
                Ok(commands) => commands,
                Err(e) => return tool_error(e),
            }
        };
        let pressure_notes: Vec<_> = commands
            .iter()
            .map(crate::stroke_notes::command_note)
            .collect();
        let stroke_flags: Vec<_> = commands
            .iter()
            .map(|c| matches!(c, Command::Stroke { .. }))
            .collect();
        let mut colors = Vec::new();
        let mut areas = Vec::with_capacity(commands.len());
        let total = commands.len();
        let mut ed = self.lock();
        ed.take_dirty();
        let t = Instant::now();
        // A dry run owns only a document copy, never the live undo history.
        let mut trial = a.dry_run.then(|| Editor::new(ed.document().clone()));
        if let Some(trial) = &mut trial
            && let Some(mut execution) = ed.take_execution()
        {
            execution.display_document(ed.document().clone());
            trial.set_execution(Some(execution));
        }
        let ed = trial.as_mut().unwrap_or(&mut ed);
        // the trial has to refuse what the real call would refuse
        ed.strict_locks = true;
        ed.take_dirty();
        ed.set_author(sumi_core::command::Author::Agent);
        let undo_mode = if a.dry_run { UndoMode::Group } else { a.undo };
        let r = ed.apply_batch_with(
            commands,
            "apply_commands",
            a.dry_run || a.on_error == OnError::Rollback,
            undo_mode == UndoMode::Group,
            |doc, cmd| {
                crate::preview::resolve_symmetry(doc, cmd);
                areas.push(crate::preview::stroke_bounds(cmd));
                if self.attached && !a.dry_run {
                    colors.push(Self::stroke_color(cmd));
                }
            },
        );
        self.note_paint_color(
            colors
                .into_iter()
                .zip(&r.painted)
                .filter_map(|(color, &painted)| color.filter(|_| painted))
                .next_back(),
        );
        let bounds = crate::preview::union(areas);
        let (outcomes, failed, rolled_back) = (r.outcomes, r.failed, r.rolled_back);
        let rollback_error = r.rollback_error;
        let execute_ms = ms_since(t);
        let mut timing = json!({ "execute_ms": execute_ms });
        if undo_mode == UndoMode::Each
            && let Some((i, duration)) = r.timings.iter().enumerate().max_by_key(|(_, d)| *d)
        {
            timing["slowest"] =
                json!({"index":i,"ms":(duration.as_secs_f64()*10_000.0).round()/10.0});
        }
        let strokes = stroke_flags
            .iter()
            .take(outcomes.len())
            .filter(|&&s| s)
            .count() as u32;
        let undo_steps = match undo_mode {
            _ if a.dry_run => 0,
            UndoMode::Group => usize::from(!outcomes.is_empty()),
            UndoMode::Each => outcomes.len(),
        };
        let batch = self.batches.fetch_add(1, Ordering::Relaxed) + 1;
        let mut body = json!({
            "batch": batch,
            "author": "agent",
            "dry_run": a.dry_run,
            "applied": outcomes.len(),
            "of": total,
            "results": outcomes,
            "rolled_back": rolled_back,
            "undo_steps": undo_steps,
            "timing": timing,
        });
        let mut stroke = 0;
        let notes = crate::stroke_notes::limited_notes(
            pressure_notes
                .into_iter()
                .zip(&stroke_flags)
                .take(outcomes.len())
                .filter_map(|(note, &is_stroke)| {
                    stroke += usize::from(is_stroke);
                    note.map(|note| (stroke, note))
                }),
        );
        if !notes.is_empty() {
            body["notes"] = json!(notes);
        }
        if r.cancelled {
            body["stopped"] = json!(format!(
                "stopped by the user after {} of {total} commands; wait for the user's instructions",
                outcomes.len()
            ));
        }
        if let Some((i, e)) = failed {
            body["failed_index"] = json!(i);
            body["error"] = json!(e.to_string());
            if let Some(e) = rollback_error {
                body["rollback_error"] = json!(format!(
                    "undoing the earlier commands failed: {e}; the first {} stay applied",
                    outcomes.len()
                ));
            }
            // an error reply carries no picture: look with get_canvas. The
            // strokes before the failure stay on the canvas and count.
            return self.note_strokes(if a.dry_run { 0 } else { strokes }, tool_error(body));
        }
        let result = self.reply(ed, body, &a.look, bounds);
        if a.dry_run {
            result
        } else {
            self.note_strokes(strokes, result)
        }
    }

    #[tool(
        description = "Undo the last change, or `steps` changes at once. A whole apply_commands call is one change unless it used undo \"each\". scope \"batch\" (default) traverses whole batches; scope \"step\" traverses individual commands. In attach mode traversal stops before user steps. preview returns a picture of the result."
    )]
    fn undo(&self, Parameters(a): Parameters<UndoArgs>) -> ToolResult {
        self.history_reply(a, false)
    }

    #[tool(
        description = "Redo the last undone change, or `steps` changes at once. preview returns a picture of the result."
    )]
    fn redo(&self, Parameters(a): Parameters<UndoArgs>) -> ToolResult {
        self.history_reply(a, true)
    }

    #[tool(
        description = "Look at the canvas: returns the flattened picture as a PNG image, scaled down so its longest side is at most max_size. region zooms into one area (small areas are enlarged by a whole-number factor: 2x, 3x, up to 8x, using nearest neighbour, only while the result fits max_size; scale reports the factor used); grid overlays labeled canvas-coordinate lines so you can read where things are. layers shows only those layers (to check one part without changing visibility). Look after every part you draw, zoomed into that part, and fix mistakes before going on (or pass preview \"auto\" to the drawing call to get the picture with it)."
    )]
    fn get_canvas(&self, Parameters(a): Parameters<GetCanvasArgs>) -> ToolResult {
        self.get_canvas_impl(a)
    }

    #[tool(
        description = "Open a BMP, TGA, PaintTool SAI 2 (.sai2) or Photoshop (.psd / .psb) file, replacing the current canvas (not undoable). Folders (with pass-through) and layer masks are kept; unsupported layer kinds and effects are reported in `warnings`. .sai2 layer ids survive saving and reopening. Repairs to invalid or duplicate file ids are listed in `warnings`."
    )]
    fn open_file(&self, Parameters(a): Parameters<FileArgs>) -> ToolResult {
        self.open_file_impl(a)
    }

    #[tool(
        description = "Save the canvas with all its layers: a path ending in .sai2 writes a PaintTool SAI 2 (.sai2) file; .psd / .psb writes Photoshop (8 bits per channel; folders keep masks, clipping, locks and pass-through; blend modes Photoshop lacks are stored as the nearest Photoshop mode with the Transparency Shapes Layer option off, and sumi reads them back; pen, shape and text layers are written as pixels and layer effects are dropped, both listed in \"notes\"; .psd is limited to 30000 px per side). For .sai2, verify=true (default false) reads the saved file back without changing the editor. Reports layer count, names, IDs, properties, mismatched IDs and pixel differences per layer and composite (premultiplied RGBA 0..32768 and straight RGBA 0..255). Pixels are compared inside the canvas only; .sai2 files do not keep paint outside it, and verification.outside_canvas.layers names the layers that lose some (identical is then false)."
    )]
    fn save_file(&self, Parameters(a): Parameters<SaveFileArgs>) -> ToolResult {
        self.save_file_impl(a)
    }

    #[tool(
        description = "Write the flattened canvas at full resolution as a baseline JPEG, over the document background or white."
    )]
    fn export_jpeg(&self, Parameters(a): Parameters<ExportJpegArgs>) -> ToolResult {
        self.export_jpeg_impl(a)
    }

    #[tool(
        description = "Write the flattened canvas as a 24-bit or 32-bit BMP with its print resolution."
    )]
    fn export_bmp(&self, Parameters(a): Parameters<ExportBitmapArgs>) -> ToolResult {
        self.export_bitmap_impl(sumi_format::BitmapFormat::Bmp, a)
    }

    #[tool(description = "Write the flattened canvas as an uncompressed 24-bit or 32-bit TGA.")]
    fn export_tga(&self, Parameters(a): Parameters<ExportBitmapArgs>) -> ToolResult {
        self.export_bitmap_impl(sumi_format::BitmapFormat::Tga, a)
    }

    #[tool(description = "Write the flattened canvas at full resolution to a PNG file.")]
    fn export_png(&self, Parameters(a): Parameters<ExportPngArgs>) -> ToolResult {
        self.export_png_impl(a)
    }
}

#[cfg(test)]
mod brush_input_tests {
    use super::*;

    #[test]
    fn window_foreground_uses_last_stroke_on_canvas() {
        let doc = Document::new(32, 32, None).unwrap();
        let layer = doc.layers[0].id;
        let mut server = SumiServer::new();
        server.attach_editor(Editor::new(doc));
        let args = json!({"commands": [
            {"op":"stroke", "layer":layer, "brush":{"size":3, "color":"#ff0000"},
             "points":[{"x":8.5,"y":8.5}]},
            {"op":"stroke", "layer":layer, "brush":{"size":3, "color":"#0000ff"},
             "points":[{"x":96.5,"y":96.5}]}
        ]});
        let reply = server
            .apply_commands(Parameters(serde_json::from_value(args).unwrap()))
            .unwrap();
        assert_ne!(reply.is_error, Some(true));
        let red = server.lock().document().layers[0].pixel(8, 8);
        assert!(red[0] > 0.0 && red[2] == 0.0);
        assert_eq!(
            server.take_window_changes().foreground,
            Some(sumi_core::Color([255, 0, 0])),
            "an off-canvas stroke replaced the last painted color"
        );
    }

    #[test]
    fn single_off_canvas_stroke_keeps_window_foreground() {
        let doc = Document::new(32, 32, None).unwrap();
        let layer = doc.layers[0].id;
        let mut server = SumiServer::new();
        server.attach_editor(Editor::new(doc));
        let args =
            json!({"layer":layer, "brush":{"size":3, "color":"#0000ff"}, "points":[[96.5,96.5]]});
        let reply = server
            .draw_stroke(Parameters(serde_json::from_value(args).unwrap()))
            .unwrap();
        assert_ne!(reply.is_error, Some(true));
        assert_eq!(server.take_window_changes().foreground, None);
    }

    #[test]
    fn saved_window_name_can_be_used_or_is_refused_on_save() {
        let doc = Document::new(32, 32, None).unwrap();
        let layer = doc.layers[0].id;
        let server = SumiServer::with_editor(Editor::new(doc));
        let args = json!({"name":"window", "brush":{"size":7, "color":"#ff0000"}});
        let saved = server
            .save_brush_preset(Parameters(serde_json::from_value(args).unwrap()))
            .unwrap();
        if saved.is_error == Some(true) {
            return;
        }
        let args = json!({"layer":layer, "brush":{"base":"window"}, "points":[[8.5,8.5]]});
        let used = server
            .draw_stroke(Parameters(serde_json::from_value(args).unwrap()))
            .unwrap();
        assert_ne!(
            used.is_error,
            Some(true),
            "accepted preset name cannot be resolved: {:?}",
            used.content
        );
        let px = server.lock().document().layers[0].pixel(8, 8);
        assert!(px[0] > 0.0 && px[1] == 0.0 && px[2] == 0.0);
    }

    #[test]
    fn reserved_names_are_rejected_and_legacy_window_preset_resolves() {
        let server = SumiServer::new();
        for name in ["window", "window:铅笔", "window:"] {
            let args = json!({"name":name, "brush":{"size":7}});
            let reply = server
                .save_brush_preset(Parameters(serde_json::from_value(args).unwrap()))
                .unwrap();
            assert_eq!(reply.is_error, Some(true));
            assert!(
                reply.content[0]
                    .as_text()
                    .unwrap()
                    .text
                    .contains("reserved")
            );
        }
        let mut saved = server.user_presets.lock().unwrap();
        let brush = sumi_core::BrushParams {
            size: 7.0,
            ..Default::default()
        };
        saved.list.push(("window".into(), String::new(), brush));
        let value = crate::brushes::resolve_brush(
            json!({"base":"window"}),
            &Default::default(),
            &saved,
            None,
        )
        .unwrap();
        assert_eq!(value["size"], 7.0);
    }

    #[test]
    fn unchanged_scratch_page_does_not_consume_user_undo() {
        let mut server = SumiServer::new();
        let page = Document::new(32, 32, None).unwrap();
        server.attach_editor(Editor::new(page.clone()));
        server.attach_window(
            crate::window::WindowState {
                foreground: sumi_core::Color::BLACK,
                background: sumi_core::Color::WHITE,
                tools: vec![],
                swatches: vec![],
                references: vec![],
                scratch_size: [32, 32],
                selected_reference: None,
                reference_budget: 0,
                foreign_batches: vec![],
            },
            Some(page),
        );
        let args = json!({"strokes":[{"brush":{"size":3},"points":[{"x":96.5,"y":96.5}]}]});
        let reply = server
            .scratch_paint(Parameters(serde_json::from_value(args).unwrap()))
            .unwrap();
        assert_ne!(reply.is_error, Some(true));
        let change = server.take_window_changes().scratch;
        if let Some(doc) = &change {
            assert!(
                doc.layers[0].tiles.is_empty(),
                "fixture unexpectedly painted in the pad"
            );
        }
        assert!(
            change.is_none(),
            "unchanged page would consume a window undo step"
        );
    }

    #[test]
    fn pixel_picker_result_can_paint_a_curved_stroke_and_replay() {
        let mut doc = Document::new(96, 96, None).unwrap();
        let layer = doc.layers[0].id;
        doc.layers[0].set_pixel(2, 2, [0.0, 0.5, 0.0, 0.5]);
        let server = SumiServer::with_editor(Editor::new(doc));
        let pick = serde_json::from_value(json!({"layer":layer,"x":2,"y":2})).unwrap();
        let result = server.pick_color(Parameters(pick)).unwrap();
        let value = serde_json::to_value(&result).unwrap();
        let picked: serde_json::Value =
            serde_json::from_str(value["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(picked["pixel_pen_opacity"], 127);
        let draw = serde_json::from_value(json!({"layer":layer, "points":[[8.5,32.5],[72.5,32.5],[72.5,84.5]],
            "brush":{"tool":"pixel_pen","color":picked["pixel_pen_color"],"details":{"pixel_opacity":picked["pixel_pen_opacity"],"curve_interpolation":true}},
            "stabilizer":"1"})).unwrap();
        assert_ne!(
            server.draw_stroke(Parameters(draw)).unwrap().is_error,
            Some(true)
        );
        let mut ed = server.lock();
        let ink = ed.document().layer(layer).unwrap();
        assert!((8..72).any(|x| (20..32).any(|y| {
            let p = ink.pixel(x, y);
            (p[3] - 127. / 255.).abs() < 0.001 && p[1] == p[3]
        })));
        let expected = ed.document().render_rgba8();
        ed.undo().unwrap();
        ed.redo().unwrap();
        assert_eq!(expected, ed.document().render_rgba8());
    }
}

#[cfg(test)]
mod vector_transform_tests {
    use super::*;

    #[test]
    fn transform_tool_preserves_ink_width_on_request() {
        let mut ed = Editor::new(Document::new(128, 128, None).unwrap());
        let sumi_core::Outcome::LayerAdded { layer } = ed
            .apply(Command::AddPenLayer {
                name: None,
                above: None,
                parent: None,
            })
            .unwrap()
        else {
            panic!("expected an ink layer")
        };
        ed.apply(
            serde_json::from_value(json!({
                "op": "pen_path", "layer": layer, "style": {"size": 4.0},
                "nodes": [{"x": 20., "y": 20.}, {"x": 40., "y": 30.}]
            }))
            .unwrap(),
        )
        .unwrap();
        let server = SumiServer::with_editor(ed);
        for (keep, expected) in [(Some(true), 4.), (None, 8.)] {
            let mut args = json!({"layer": layer, "scale_x": 2., "scale_y": 2.});
            if let Some(keep) = keep {
                args["keep_line_width"] = json!(keep);
            }
            let response = server
                .transform_layer(Parameters(serde_json::from_value(args).unwrap()))
                .unwrap();
            assert_ne!(response.is_error, Some(true));
            let mut ed = server.lock();
            let line = ed
                .document()
                .layer(layer)
                .unwrap()
                .linework
                .as_ref()
                .unwrap()
                .paths();
            assert_eq!(line[0].size, Some(expected));
            ed.undo().unwrap();
        }
        let path = server
            .lock()
            .document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .shapes[0]
            .paths[0]
            .id;
        let args = json!({"layer":layer, "translate_x":5., "nodes":[{"path":path,"node":1}]});
        let response = server
            .transform_layer(Parameters(serde_json::from_value(args).unwrap()))
            .unwrap();
        assert_ne!(response.is_error, Some(true));
        let ed = server.lock();
        let paths = ed
            .document()
            .layer(layer)
            .unwrap()
            .linework
            .as_ref()
            .unwrap()
            .paths();
        assert_eq!((paths[0].nodes[0].x, paths[0].nodes[1].x), (20., 45.));
    }
}

#[cfg(test)]
mod symmetry_ruler_tests {
    use super::*;

    #[test]
    fn review_batch_stroke_captures_active_ruler() {
        let doc = Document::new(40, 40, None).unwrap();
        let layer = doc.layers[0].id;
        let server = SumiServer::with_editor(Editor::new(doc));
        let add = serde_json::from_value(json!({"center":[20.,20.]})).unwrap();
        assert_ne!(
            server.add_symmetry_ruler(Parameters(add)).unwrap().is_error,
            Some(true)
        );
        let mut stroke = json!({"layer":layer, "brush":{"size":3.0}, "points":[[6,8],[12,8]]});
        let args = serde_json::from_value(stroke.clone()).unwrap();
        assert_ne!(
            server.draw_stroke(Parameters(args)).unwrap().is_error,
            Some(true)
        );
        let expected = server.lock().document().render_rgba8();
        assert!(server.lock().document().layer(layer).unwrap().pixel(30, 8)[3] > 0.);
        server.lock().undo().unwrap();
        stroke["op"] = json!("stroke");
        let batch = serde_json::from_value(json!({"commands":[stroke]})).unwrap();
        let response = server.apply_commands(Parameters(batch)).unwrap();
        assert_ne!(response.is_error, Some(true));
        let ed = server.lock();
        let pixels = ed.document().layer(layer).unwrap();
        assert!(
            pixels.pixel(9, 8)[3] > 0.,
            "batch did not draw the source stroke"
        );
        assert!(
            pixels.pixel(30, 8)[3] > 0.,
            "batch omitted the mirrored stroke"
        );
        assert!(ed.document().render_rgba8() == expected);
    }

    #[test]
    fn batch_records_symmetry_after_each_ruler_change() {
        use sumi_format::history::Entry;

        let doc = Document::new(40, 40, None).unwrap();
        let layer = doc.layers[0].id;
        let server = SumiServer::with_editor(Editor::new(doc));
        let add = serde_json::from_value(json!({"center":[20.,20.]})).unwrap();
        assert_ne!(
            server.add_symmetry_ruler(Parameters(add)).unwrap().is_error,
            Some(true)
        );
        let (guide, active) = {
            let ed = server.lock();
            let r = ed.document().active_symmetry_ruler().unwrap();
            (r.id, r.symm.as_ref().unwrap().symmetry())
        };
        let explicit = json!({"kind":"line","angle":0.,"center":[3.,4.]});
        let stroke = json!({"op":"stroke","layer":layer,"points":[[8,8]]});
        let mut overridden = stroke.clone();
        overridden["symmetry"] = explicit.clone();
        let args = serde_json::from_value(json!({"commands":[
            {"op":"set_layer","layer":guide,"visible":false}, stroke,
            {"op":"set_layer","layer":guide,"visible":true}, stroke, overridden
        ]}))
        .unwrap();
        server.lock().start_recording();
        assert_ne!(
            server.apply_commands(Parameters(args)).unwrap().is_error,
            Some(true)
        );
        let captured: Vec<_> = server
            .lock()
            .take_recording()
            .into_iter()
            .map(Entry::from)
            .filter_map(|entry| match entry {
                Entry::Apply {
                    cmd: Command::Stroke { symmetry, .. },
                    ..
                } => Some(symmetry),
                _ => None,
            })
            .collect();
        assert_eq!(
            captured,
            [
                None,
                Some(active),
                Some(serde_json::from_value(explicit).unwrap())
            ]
        );
    }

    #[test]
    fn tool_strokes_capture_the_active_ruler_and_allow_an_explicit_override() {
        let doc = Document::new(40, 40, None).unwrap();
        let raster = doc.layers[0].id;
        let server = SumiServer::with_editor(Editor::new(doc));
        let add = serde_json::from_value(json!({"center":[20.,20.]})).unwrap();
        assert_ne!(
            server.add_symmetry_ruler(Parameters(add)).unwrap().is_error,
            Some(true)
        );
        let guide = server.lock().document().active_symmetry_ruler().unwrap().id;
        let draw = |override_geometry: Option<serde_json::Value>| {
            let mut args = json!({"layer":raster, "brush":{"size":3.0}, "points":[[6,8],[12,8]]});
            if let Some(s) = override_geometry {
                args["symmetry"] = s;
            }
            let args = serde_json::from_value(args).unwrap();
            assert_ne!(
                server.draw_stroke(Parameters(args)).unwrap().is_error,
                Some(true)
            );
        };
        draw(None);
        {
            let mut ed = server.lock();
            assert!(ed.document().layer(raster).unwrap().pixel(30, 8)[3] > 0.);
            ed.undo().unwrap();
        }
        draw(Some(json!({"kind":"line","angle":0.,"center":[20.,20.]})));
        let ed = server.lock();
        let pixels = ed.document().layer(raster).unwrap();
        assert_eq!(pixels.pixel(30, 8)[3], 0.);
        assert!(pixels.pixel(10, 32)[3] > 0.);
        drop(ed);
        let update =
            serde_json::from_value(json!({"layer":guide, "divisions":4, "mirror":false})).unwrap();
        assert_ne!(
            server
                .set_symmetry_ruler(Parameters(update))
                .unwrap()
                .is_error,
            Some(true)
        );
        let info = SumiServer::info_json(&server.lock());
        let row = info["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == guide)
            .unwrap();
        assert_eq!(row["symm"]["divisions"], 4);
        assert_eq!(row["symm"]["mirror"], false);
    }
}

#[cfg(test)]
mod text_run_tests {
    use super::*;

    #[test]
    fn set_text_accepts_runs_rejects_conflicts_and_keeps_legacy_args() {
        let mut editor = Editor::new(Document::new(200, 100, None).unwrap());
        let sumi_core::Outcome::LayerAdded { layer } = editor
            .apply(
                serde_json::from_value(json!({
                    "op":"add_text_layer", "x":10, "y":10, "text":"A"
                }))
                .unwrap(),
            )
            .unwrap()
        else {
            panic!()
        };
        let server = SumiServer::with_editor(editor);
        let runs = json!([
            {"text":"A", "font":"Arial", "size":24, "color":"#000000"},
            {"text":"B", "font":"Arial", "size":36, "color":"#ff0000", "bold":true}
        ]);
        let reply = server
            .set_text(Parameters(
                serde_json::from_value(json!({
                    "layer":layer, "runs":runs, "vertical":true, "x":15
                }))
                .unwrap(),
            ))
            .unwrap();
        assert_ne!(reply.is_error, Some(true));
        let expected: Vec<sumi_core::text::TextRun> = serde_json::from_value(runs.clone()).unwrap();
        {
            let editor = server.lock();
            let text = editor
                .document()
                .layer(layer)
                .unwrap()
                .text
                .as_ref()
                .unwrap();
            assert_eq!(text.runs, expected);
            assert_eq!(text.origin, [15.0, 10.0]);
            assert!(text.vertical);
        }
        let state = server.lock().state_id();
        let reply = server
            .set_text(Parameters(
                serde_json::from_value(json!({
                    "layer":layer, "runs":runs, "text":"conflict"
                }))
                .unwrap(),
            ))
            .unwrap();
        assert_eq!(reply.is_error, Some(true));
        assert_eq!(server.lock().state_id(), state);
        let legacy: SetTextArgs =
            serde_json::from_value(json!({"layer":layer, "text":"legacy"})).unwrap();
        assert!(legacy.runs.is_none());
        assert_ne!(
            server.set_text(Parameters(legacy)).unwrap().is_error,
            Some(true)
        );
        let editor = server.lock();
        let text = editor
            .document()
            .layer(layer)
            .unwrap()
            .text
            .as_ref()
            .unwrap();
        assert_eq!(text.runs.len(), 1);
        assert_eq!(text.plain_text(), "legacy");
        assert!(text.runs[0].same_style(&expected[0]));
        assert!(
            serde_json::to_value(schemars::schema_for!(SetTextArgs)).unwrap()["properties"]
                .get("runs")
                .is_some()
        );
    }
}
