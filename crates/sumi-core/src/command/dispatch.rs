//! Dispatching commands to editing operations.

use super::{Command, Editor, Outcome, Revert, SampleSource, check_locks, effects, ops, pen, tree};
use crate::error::{Error, Result};
use crate::layer::Target;
use crate::selection::Mask;

fn check_transformable_layers(doc: &crate::Document, what: &str) -> Result<()> {
    if doc
        .walk()
        .into_iter()
        .any(|l| l.foreign.is_some() && l.pers.is_none() && l.symm.is_none())
    {
        return doc.check_no_foreign(what);
    }
    Ok(())
}
impl Editor {
    pub(super) fn execute(&mut self, cmd: Command) -> Result<(Outcome, Revert)> {
        let doc = &mut self.doc;
        check_locks(doc, &cmd)?;
        if self.strict_locks {
            super::check_strict_locks(doc, &cmd)?;
        }
        match cmd {
            Command::SetEffectColor { color } => Ok(done(Revert::EffectColor(std::mem::replace(
                &mut doc.effect_color,
                color,
            )))),
            Command::SetCanvasBackground { background } => {
                if !background.is_selectable() {
                    return Err(Error::Invalid(format!(
                        "unknown canvas background mode {:#x}",
                        background.mode
                    )));
                }
                Ok(done(Revert::CanvasBackground(
                    doc.set_canvas_background(background),
                )))
            }
            Command::AdjustHueSaturation { .. }
            | Command::AdjustBrightnessContrast { .. }
            | Command::GaussianBlur { .. }
            | Command::LuminanceToOpacity { .. }
            | Command::Outline { .. }
            | Command::Gradient { .. } => effects::apply(doc, &cmd).map(done),
            Command::AddLayer {
                name,
                above,
                parent,
            } => tree::add_layer(doc, name, above, parent, None),
            Command::AddFolder {
                name,
                above,
                parent,
                pass_through,
            } => tree::add_layer(doc, name, above, parent, Some(pass_through)),
            Command::DeleteLayer { layer } => tree::delete_layer(doc, layer).map(done),
            Command::AddSymmetryRulerLayer {
                name,
                above,
                parent,
                ruler,
            } => super::persgrid::add_symmetry(doc, name, above, parent, ruler),
            Command::SetSymmetryRuler { layer, ruler } => {
                super::persgrid::set_symmetry(doc, layer, ruler).map(done)
            }
            Command::MaterializeSymmetry { layer, paths } => {
                pen::materialize_symmetry(doc, layer, &paths).map(done)
            }
            Command::AddPerspectiveRulerLayer {
                name,
                above,
                parent,
                points,
                ruler,
            } => super::persgrid::add_ruler(doc, name, above, parent, points, ruler),
            Command::SetPerspectiveRuler { layer, ruler } => {
                super::persgrid::set_ruler(doc, layer, ruler).map(done)
            }
            Command::AddGridLayer {
                name,
                above,
                parent,
                points,
                grid,
            } => super::persgrid::add(doc, name, above, parent, points, grid.map(|g| *g)),
            Command::SetGrid { layer, grid } => super::persgrid::set(doc, layer, grid).map(done),
            Command::AddTextLayer {
                name,
                above,
                parent,
                x,
                y,
                text,
                font,
                size,
                color,
                bold,
                italic,
                vertical,
            } => {
                let mut content = crate::text::TextLayer::new(
                    [x, y],
                    crate::text::TextRun {
                        text: super::text::line_breaks(text),
                        font,
                        size,
                        color,
                        bold,
                        italic,
                    },
                );
                content.vertical = vertical;
                super::text::add(doc, name, above, parent, content)
            }
            Command::SetText {
                layer,
                runs,
                text,
                font,
                size,
                color,
                bold,
                italic,
                vertical,
                hinted,
                x,
                y,
            } => super::text::set(
                doc,
                layer,
                super::text::Change {
                    runs: runs.map(|runs| {
                        let one = |r: crate::text::TextRun| crate::text::TextRun {
                            text: super::text::line_breaks(r.text),
                            ..r
                        };
                        runs.into_iter().map(one).collect()
                    }),
                    text: text.map(super::text::line_breaks),
                    font,
                    size,
                    color,
                    bold,
                    italic,
                    vertical,
                    hinted,
                    x,
                    y,
                },
            )
            .map(done),
            Command::AddPenLayer {
                name,
                above,
                parent,
            } => pen::add_pen_layer(doc, name, above, parent),
            Command::AddShapeLayer {
                name,
                above,
                parent,
            } => pen::add_shape_layer(doc, name, above, parent),
            Command::AddFigurePath {
                layer,
                nodes,
                color,
                symmetry,
            } => pen::add_figure_path(doc, layer, nodes, color, symmetry),
            Command::AddFigure {
                layer,
                kind,
                rect,
                color,
                symmetry,
            } => pen::add_figure(doc, layer, kind, rect, color, symmetry),
            Command::PenStroke {
                symmetry,
                layer,
                points,
                style,
                tolerance,
                pressure_points,
                curve,
                trim_hooks,
            } => pen::pen_stroke(
                doc,
                layer,
                &points,
                &style,
                symmetry,
                pen::Fitting {
                    tolerance,
                    pressure_points,
                    curve,
                    trim_hooks,
                },
            ),
            Command::PenPath {
                symmetry,
                layer,
                nodes,
                closed,
                style,
                curve,
            } => pen::pen_path(doc, layer, nodes, closed, &style, curve, symmetry),
            Command::DeletePenPaths { layer, paths } => {
                pen::delete_paths(doc, layer, &paths).map(done)
            }
            Command::ErasePenLines {
                layer,
                points,
                radius,
                extent,
            } => pen::erase_lines(doc, layer, &points, radius, extent).map(done),
            Command::ErasePenLayers {
                layer,
                points,
                radius,
                extent,
                scopes,
            } => pen::erase_layers(doc, layer, &points, radius, extent, &scopes).map(done),
            Command::SetPenStyle {
                layer,
                paths,
                color,
                size,
                density,
                hardness,
                binary,
            } => pen::set_style(
                doc,
                layer,
                &paths,
                pen::StyleChange {
                    color,
                    size,
                    density,
                    hardness,
                    binary,
                },
            )
            .map(done),
            Command::EditPenPressure { layer, changes } => {
                pen::edit_pressure(doc, layer, &changes).map(done)
            }
            Command::SetPenPath {
                layer,
                path,
                nodes,
                closed,
            } => pen::set_path(doc, layer, path, &nodes, closed).map(done),
            Command::MovePenPaths {
                layer,
                paths,
                dx,
                dy,
            } => pen::move_paths(doc, layer, &paths, dx, dy).map(done),
            Command::EditPenGeometry { layer, edit } => pen::geometry(doc, layer, &edit),
            Command::RasterizeLayer { layer } => pen::rasterize(doc, layer).map(done),
            Command::SetLayer {
                layer,
                name,
                opacity,
                visible,
                blend,
                clipping,
                pass_through,
                locks,
                selection_source,
            } => {
                if let Some(o) = opacity
                    && !(o.is_finite() && (0.0..=1.0).contains(&o))
                {
                    return Err(Error::Invalid(format!(
                        "opacity must be in 0..=1 (a fraction: 50 % = 0.5), got {o}"
                    )));
                }
                let l = doc.layer_mut(layer)?;
                if pass_through.is_some() && !l.is_folder() {
                    return Err(Error::Invalid(format!(
                        "pass_through is for folders only; layer {layer} is a raster layer"
                    )));
                }
                let old = l.props.clone();
                if let Some(n) = name {
                    l.props.name = n;
                }
                if let Some(o) = opacity {
                    // `.sai2` (and SAI's slider) keep whole percents: round
                    // now so the canvas looks the same after save and open.
                    l.props.opacity = (o * 100.0).round() / 100.0;
                }
                if let Some(v) = visible {
                    l.props.visible = v;
                }
                if let Some(b) = blend {
                    l.props.blend = b;
                }
                if let Some(c) = clipping {
                    l.props.clipping = c;
                }
                if let Some(p) = pass_through {
                    l.props.pass_through = p;
                }
                if let Some(k) = locks {
                    l.props.locks = k;
                }
                if let Some(s) = selection_source {
                    l.props.selection_source = s;
                }
                let own = Revert::Props { layer, props: old };
                if visible == Some(true) && l.is_symmetry_ruler() {
                    let mut all = vec![own];
                    all.extend(super::persgrid::deactivate_other_symmetry(doc, layer));
                    return Ok((Outcome::Done, Revert::Group(all)));
                }
                if visible == Some(true) && l.is_perspective_ruler() {
                    let mut all = vec![own];
                    all.extend(super::persgrid::deactivate_other_rulers(doc, layer));
                    return Ok((Outcome::Done, Revert::Group(all)));
                }
                if visible == Some(true) && l.grid.is_some() {
                    let mut all = vec![own];
                    all.extend(super::persgrid::deactivate_others(doc, layer));
                    return Ok((Outcome::Done, Revert::Group(all)));
                }
                Ok((Outcome::Done, own))
            }
            Command::SetLayerEffect {
                layer,
                fringe,
                binary,
            } => {
                if fringe.is_some() && binary.is_some() {
                    return Err(Error::Invalid(
                        "a layer has one effect: give fringe or binary, not both".into(),
                    ));
                }
                if let Some(f) = &fringe
                    && (!(1..=15).contains(&f.width) || f.strength > 100)
                {
                    return Err(Error::Invalid(
                        "fringe width must be 1..=15 and strength 0..=100".into(),
                    ));
                }
                if let Some(b) = &binary
                    && b.threshold > 100
                {
                    return Err(Error::Invalid("binary threshold must be 0..=100".into()));
                }
                let l = doc.layer_mut(layer)?;
                if l.is_folder() {
                    return Err(Error::Invalid(format!(
                        "layer {layer} is a folder: folders have no layer effect in SAI"
                    )));
                }
                let old = l.props.clone();
                l.props.fringe = fringe;
                l.props.binary = binary;
                Ok((Outcome::Done, Revert::Props { layer, props: old }))
            }
            Command::SetPaper { layer, paper } => {
                if let Some(p) = &paper
                    && (p.strength > 100 || !(10..=500).contains(&p.scale) || p.name.is_empty())
                {
                    return Err(Error::Invalid(
                        "paper needs a name, strength 0..=100 and scale 10..=500".into(),
                    ));
                }
                let l = doc.layer_mut(layer)?;
                let old = l.props.clone();
                l.props.paper = paper;
                let props = Revert::Props { layer, props: old };
                if l.linework.is_some() {
                    // pen lines take the paper when they are drawn
                    let tiles = pen::redraw(doc, layer)?;
                    return Ok((Outcome::Done, Revert::Group(vec![props, tiles])));
                }
                Ok((Outcome::Done, props))
            }
            Command::MoveLayer {
                layer,
                parent,
                index,
            } => tree::move_layer(doc, layer, parent, index).map(done),
            Command::GroupLayers { layers, name } => tree::group_layers(doc, &layers, name),
            Command::Ungroup { folder } => tree::ungroup(doc, folder).map(done),
            Command::MergeFolder { folder } => tree::merge_folder(doc, folder).map(done),
            Command::DuplicateLayer { layer } => tree::duplicate_layer(doc, layer),
            Command::InsertLayerData { above, data } => tree::insert_layer_data(doc, above, &data),
            Command::MergeDown { layer, keep_upper } => {
                tree::merge_down(doc, layer, keep_upper).map(done)
            }
            Command::MergeClippingGroup { layer } => {
                tree::merge_clipping_group(doc, layer).map(done)
            }
            Command::MergeVisible => tree::merge_all(doc, false),
            Command::PasteImage {
                name,
                above,
                x,
                y,
                width,
                height,
                rgba,
            } => tree::paste_image(doc, name, above, (x, y), (width, height), &rgba),
            Command::Flatten => tree::merge_all(doc, true),
            Command::BucketFill {
                layer,
                x,
                y,
                color,
                source,
                tolerance,
                mode,
                gap,
                expand,
                omissions,
                antialias,
                ignore_filled,
                opacity,
            } => {
                let options = crate::selection::WandOptions {
                    tolerance,
                    mode,
                    gap,
                    expand,
                    omissions,
                    antialias,
                };
                let source = source.unwrap_or(SampleSource::Layer(layer));
                ops::bucket_fill(
                    doc,
                    layer,
                    x,
                    y,
                    source,
                    options,
                    ignore_filled,
                    color,
                    opacity,
                )
                .map(done)
            }
            Command::Stroke {
                layer,
                brush,
                points,
                target,
                symmetry,
            } => tree::stroke(doc, layer, &brush, &points, target, symmetry).map(done),
            Command::Fill {
                layer,
                color,
                opacity,
                target: Target::Pixels,
            } => ops::fill(doc, layer, color, opacity).map(done),
            Command::Fill {
                layer,
                color,
                opacity,
                target: Target::Mask,
            } => tree::fill_mask(doc, layer, color, opacity).map(done),
            Command::Clear {
                layer,
                target: Target::Pixels,
            } => ops::clear(doc, layer).map(done),
            Command::Clear {
                layer,
                target: Target::Mask,
            } => tree::clear_mask(doc, layer).map(done),
            Command::Fill {
                target: Target::Selection,
                ..
            }
            | Command::Clear {
                target: Target::Selection,
                ..
            } => Err(Error::Invalid(
                "target selection is supported only by stroke".into(),
            )),
            Command::AddMask { layer, init } => tree::add_mask(doc, layer, init).map(done),
            Command::DeleteMask { layer } => tree::delete_mask(doc, layer).map(done),
            Command::ApplyMask { layer } => tree::apply_mask(doc, layer).map(done),
            Command::InvertMask { layer } => tree::invert_mask(doc, layer).map(done),
            Command::SetMaskEnabled { layer, enabled } => {
                tree::set_mask_enabled(doc, layer, enabled).map(done)
            }
            Command::SelectRect {
                x0,
                y0,
                x1,
                y1,
                combine,
            } => ops::select_rect(doc, [x0, y0, x1, y1], combine).map(done),
            Command::SelectEllipse {
                x0,
                y0,
                x1,
                y1,
                combine,
                antialias,
            } => ops::select_ellipse(doc, [x0, y0, x1, y1], antialias, combine).map(done),
            Command::SelectPolygon {
                points,
                combine,
                antialias,
            } => ops::select_polygon(doc, &points, antialias, combine).map(done),
            Command::SelectWand {
                x,
                y,
                source,
                tolerance,
                mode,
                gap,
                expand,
                omissions,
                antialias,
                ignore_selected,
                combine,
            } => {
                let options = crate::selection::WandOptions {
                    tolerance,
                    mode,
                    gap,
                    expand,
                    omissions,
                    antialias,
                };
                ops::select_wand(doc, x, y, source, options, ignore_selected, combine).map(done)
            }
            Command::SelectAll => {
                ops::check_work_area(doc.width, doc.height)?;
                let all = Mask::all(doc.width, doc.height);
                Ok(done(ops::set_selection(doc, all)))
            }
            Command::Deselect => Ok(done(ops::set_selection(doc, Mask::new()))),
            Command::InvertSelection => ops::invert_selection(doc).map(done),
            Command::GrowSelection { pixels, grow } => {
                ops::grow_selection(doc, pixels, grow).map(done)
            }
            Command::ShrinkSelection {
                pixels,
                canvas_border,
            } => ops::shrink_selection(doc, pixels, canvas_border).map(done),
            Command::FeatherSelection { radius } => ops::feather_selection(doc, radius).map(done),
            Command::SelectFromLayerOpacity { layer, combine } => {
                ops::select_from_opacity(doc, layer, combine).map(done)
            }
            Command::MovePixels { layer, dx, dy } => ops::move_pixels(doc, layer, dx, dy).map(done),
            Command::TransformLayer {
                layer,
                matrix,
                scale_x,
                scale_y,
                rotate_degrees,
                translate_x,
                translate_y,
                center,
                nodes,
                keep_line_width,
                mode,
            } => {
                let simple = ops::SimpleTransform {
                    scale_x,
                    scale_y,
                    rotate_degrees,
                    translate_x,
                    translate_y,
                    center,
                };
                ops::transform_layer(doc, layer, matrix, simple, mode, keep_line_width, &nodes)
                    .map(done)
            }
            Command::WarpLayer {
                layer,
                corners,
                perspective,
                source_rect,
                mode,
            } => ops::warp_layer(doc, layer, corners, perspective, source_rect, mode).map(done),
            Command::GridWarpLayer { layer, grid, mode } => {
                ops::grid_warp_layer(doc, layer, &grid, mode).map(done)
            }
            Command::FlipLayer { layer, horizontal } => {
                ops::flip_layer(doc, layer, horizontal).map(done)
            }
            Command::RotateLayer90 { layer, clockwise } => {
                ops::rotate_layer_90(doc, layer, clockwise).map(done)
            }
            Command::FlipCanvas { horizontal } => {
                check_transformable_layers(doc, "flip the canvas")?;
                ops::flip_canvas(doc, horizontal).map(done)
            }
            Command::RotateCanvas90 { clockwise } => {
                check_transformable_layers(doc, "rotate the canvas")?;
                ops::rotate_canvas_90(doc, clockwise).map(done)
            }
            Command::SetCanvasPrint { print, size } => {
                let size = size.filter(|s| s.dimensions() != (doc.width, doc.height));
                if size.is_some() {
                    check_transformable_layers(doc, "change the canvas size")?;
                }
                ops::set_canvas_print(doc, print, size).map(done)
            }
            Command::TrimCanvas => {
                check_transformable_layers(doc, "trim the canvas")?;
                ops::trim_canvas(doc).map(done)
            }
            Command::ResizeCanvas {
                width,
                height,
                anchor,
            } => {
                check_transformable_layers(doc, "change the canvas size")?;
                ops::resize_canvas(doc, width, height, anchor).map(done)
            }
            Command::ExtendCanvas {
                left,
                top,
                right,
                bottom,
            } => {
                check_transformable_layers(doc, "change the canvas size")?;
                ops::extend_canvas(doc, left, top, right, bottom).map(done)
            }
            Command::ResampleCanvas {
                width,
                height,
                mode,
            } => {
                check_transformable_layers(doc, "change the canvas resolution")?;
                ops::resample_canvas(doc, width, height, mode).map(done)
            }
        }
    }
}

fn done(revert: Revert) -> (Outcome, Revert) {
    (Outcome::Done, revert)
}
