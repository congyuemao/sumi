//! Canvas drawing, texture updates and gesture previews.

use super::*;

use sumi_core::StrokePreview;

/// Main-canvas frame timings for the opt-in display timing session.
#[derive(Default)]
pub(crate) struct FrameLog {
    last: Option<std::time::Instant>,
    /// Canvas work (input, previews, CPU and GPU display updates) and the
    /// interval since the previous frame (includes presenting), in ms, and
    /// whether the GPU showed the frame.
    pub(crate) frames: Vec<(f64, f64, bool)>,
}

impl FrameLog {
    fn record(&mut self, started: std::time::Instant, gpu: bool) {
        let now = std::time::Instant::now();
        let work = (now - started).as_secs_f64() * 1000.0;
        let interval = self
            .last
            .map_or(work, |l| (started - l).as_secs_f64() * 1000.0);
        self.last = Some(started);
        self.frames.push((work, interval, gpu));
    }
}

/// Expand display damage without adding replacements to the preview.
pub(super) fn redraw_preview_tiles(
    ctx: &egui::Context,
    doc: &Document,
    layer: LayerId,
    stale: &mut HashSet<TileKey>,
    tiles: &mut crate::canvas::TileTextures,
    gpu: &mut crate::gpu_display::GpuDisplay,
    keys: HashSet<TileKey>,
) {
    let mut damage = doc.composite_damage(layer, keys.into_iter());
    if !stale.is_empty() {
        damage.extend(tiles.take_stale_damage(doc, stale));
    }
    tiles.preview_layer = Some(layer);
    let dirty = Dirty::Tiles(damage);
    tiles.invalidate(&dirty);
    gpu.invalidate(&dirty);
    // The main canvas synchronizes auxiliary views before polling a preview.
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// What moving pixels, a transform or a pending gradient shows on one layer
/// (taking the fields, so the textures can be borrowed beside it).
pub(super) fn layer_preview<'a>(
    move_drag: Option<&'a MoveDrag>,
    transform: &'a Option<Transform>,
    grad: &'a Option<gradient::GradDrag>,
) -> Option<StrokePreview<'a>> {
    let d = move_drag.and_then(|d| d.preview.as_ref());
    let t = transform.as_ref().and_then(|t| t.preview.as_ref());
    let g = grad.as_ref().and_then(|g| g.preview());
    d.or(t).or(g).map(|p| p.as_stroke_preview())
}

impl App {
    /// The canvas textures (for the self-test).
    pub(crate) fn canvas_tiles(&self) -> &crate::canvas::TileTextures {
        &self.doc.tiles
    }

    pub(crate) fn selftest_display_pixels(&self, label: &str, expect_gpu: bool) {
        if self.gpu_display.no_adapter {
            println!("selftest: SKIP GPU display checks: no compatible adapter");
            return;
        }
        crate::selftest::check(
            label,
            self.gpu_display.active == expect_gpu,
            "display backend",
        );
        self.selftest_shown_pixels_match(label);
    }

    /// What the canvas shows equals the document composited afresh.
    pub(crate) fn selftest_shown_pixels_match(&self, label: &str) {
        let shown = if self.gpu_display.active {
            &self.gpu_display.pixels
        } else {
            &self.doc.tiles.pixels
        };
        // what the canvas shows on one layer: a stroke, moved or
        // transformed pixels, a gradient
        let preview = self
            .doc
            .drag
            .stroke()
            .map(|s| s.builder.preview(s.layer))
            .or_else(|| {
                layer_preview(
                    self.doc.drag.move_drag(),
                    &self.doc.transform,
                    &self.doc.grad,
                )
            });
        let mut keys: Vec<_> = shown.keys().copied().collect();
        keys.sort_unstable();
        let expected =
            self.doc
                .editor
                .document()
                .render_tiles_premul8(&keys, preview.as_ref(), None);
        let delta = keys
            .iter()
            .zip(expected)
            .flat_map(|(k, pixels)| {
                shown[k]
                    .iter()
                    .zip(pixels)
                    .map(|(a, b)| a.abs_diff(b))
                    .collect::<Vec<_>>()
            })
            .max()
            .unwrap_or(255);
        crate::selftest::check(
            &format!("{label} pixels match CPU"),
            delta <= 1,
            format!("max delta={delta}, tiles={}", keys.len()),
        );
    }

    pub fn reset_view_position(&mut self) {
        if self.ui_cfg.reset_view_fit {
            self.request_fit();
        } else {
            let doc = self.doc.editor.document();
            self.view.center_on(
                self.canvas_area,
                egui::pos2(doc.width as f32 / 2.0, doc.height as f32 / 2.0),
            );
            self.auto_fit = false;
        }
    }

    pub fn request_fit(&mut self) {
        self.needs_fit = true;
        self.auto_fit = true;
    }

    /// Zoom to an absolute level around the middle of the canvas area.
    pub fn zoom_to(&mut self, zoom: f32) {
        self.pending_zoom = Some(zoom);
        self.auto_fit = false;
    }

    /// Recompute the move / transform previews when they are out of date
    /// (throttled for large areas) and show them.
    pub(super) fn update_previews(&mut self, ctx: &egui::Context) {
        let state = self.doc.editor.state_id();
        if self.doc.drag.stroke().is_none()
            && self.doc.drag.move_drag().is_none()
            && self.doc.transform.is_none()
            && self.doc.grad.is_none()
        {
            // nothing previewed on one layer: free the kept composites,
            // unless a layer's opacity slider is being dragged
            if ctx.input(|i| i.pointer.any_down()) {
                self.doc.tiles.drop_stale_cache(state);
            } else {
                self.doc.tiles.end_stroke();
            }
        }
        let doc = self.doc.editor.document();
        if let Some(d) = self.doc.drag.move_drag_mut()
            && d.offset != d.shown
        {
            if d.throttle.ready() {
                let sel = doc.selection_arc();
                let (dx, dy) = d.offset;
                let layer = d.layer;
                let p = d.throttle.run(|| {
                    compute_preview(
                        doc,
                        layer,
                        |t| transform::shift_pixels(t, &sel, dx, dy),
                        |w| Some(w.translated(f64::from(dx), f64::from(dy))),
                    )
                });
                let keys = crate::xform::Preview::replace(doc, &mut d.preview, p);
                d.shown = d.offset;
                redraw_preview_tiles(
                    ctx,
                    doc,
                    layer,
                    &mut self.doc.stale_tiles,
                    &mut self.doc.tiles,
                    &mut self.gpu_display,
                    keys,
                );
            } else {
                ctx.request_repaint();
            }
        }
        let layer = self
            .doc
            .transform
            .as_ref()
            .map_or(self.doc.active_layer, |t| t.layer);
        let mut redraw_preview_tiles =
            |tiles: &mut TileTextures, gpu: &mut crate::gpu_display::GpuDisplay, keys| {
                redraw_preview_tiles(ctx, doc, layer, &mut self.doc.stale_tiles, tiles, gpu, keys);
            };
        let level = sumi_core::transform::drag::level_for_zoom(self.view.zoom);
        if let Some(t) = self.doc.transform.as_mut() {
            let dragging = t.drag.is_some();
            let g = &self.tool_gestures;
            let layer = t.layer;
            // raster layers: in the background, as SAI (see `xform::worker`)
            if t.worker.as_ref().is_none_or(|w| !w.matches(state, layer)) {
                let restarted = t.worker.is_some();
                t.worker = crate::xform::worker::Worker::start(doc, layer, state, ctx);
                t.still_pending = false;
                if restarted && t.preview.is_some() {
                    t.dirty = true;
                }
            }
            if t.worker.is_some() {
                // a drag preview while dragging; the stationary one after it
                // (also when the view zoomed to another pyramid level mid-drag)
                let level_changed = dragging && t.drag_level.is_some_and(|l| l != level);
                let need = if t.dirty || level_changed {
                    Some(dragging)
                } else if !dragging && t.preview_fast && !t.still_pending {
                    Some(false)
                } else {
                    None
                };
                if let Some(drag) = need {
                    use crate::xform::worker::Job;
                    let target = t.target();
                    let job = if drag {
                        Job::Drag {
                            target,
                            level,
                            mode: g.drag_sample,
                        }
                    } else {
                        Job::Still {
                            target,
                            mode: g.preview_sample,
                        }
                    };
                    if let Some(w) = t.worker.as_mut() {
                        w.send(job);
                    }
                    t.dirty = false;
                    t.still_pending = !drag;
                    t.drag_level = drag.then_some(level);
                }
                if let Some((drag, outcome)) = t.worker.as_mut().and_then(|w| w.poll()) {
                    let p = outcome.unwrap_or_else(|why| {
                        self.status = format!("⚠ {why}");
                        None
                    });
                    let keys = crate::xform::Preview::replace(doc, &mut t.preview, p);
                    t.preview_fast = drag;
                    if !drag && t.worker.as_ref().is_some_and(|w| !w.busy()) {
                        t.still_pending = false;
                    }
                    redraw_preview_tiles(&mut self.doc.tiles, &mut self.gpu_display, keys);
                }
                return;
            }
            // vector layers: synchronous and throttled
            let want = t.dirty || (!dragging && t.preview_fast);
            if want {
                if t.throttle.ready() || !dragging {
                    let sel = doc.selection_arc();
                    let mode = if dragging {
                        g.drag_sample
                    } else {
                        g.preview_sample
                    };
                    let mut th = std::mem::take(&mut t.throttle);
                    let p = {
                        let tr: &Transform = t;
                        th.run(|| {
                            compute_preview(
                                doc,
                                layer,
                                |s| tr.run(s, &sel, mode),
                                |w| {
                                    w.frame_transformed(&tr.nodes, tr.matrix(), g.keep_line_width)
                                        .ok()
                                },
                            )
                        })
                    };
                    t.throttle = th;
                    let keys = crate::xform::Preview::replace(doc, &mut t.preview, p);
                    t.dirty = false;
                    t.preview_fast = dragging;
                    redraw_preview_tiles(&mut self.doc.tiles, &mut self.gpu_display, keys);
                } else {
                    ctx.request_repaint();
                }
            }
        }
    }

    /// Upload whatever changed in the document since the last frame.
    pub(super) fn sync_textures(&mut self, ctx: &egui::Context) {
        self.sync_visible_textures(ctx, self.canvas_area);
    }

    fn sync_visible_textures(&mut self, ctx: &egui::Context, clip: Rect) {
        let dirty = self
            .doc
            .tiles
            .invalidate_document(&mut self.doc.editor, &mut self.doc.stale_tiles);
        self.gpu_display.invalidate(&dirty);
        if ctx.viewport_id() == egui::ViewportId::ROOT {
            let region = crate::canvas::ViewRegion::clipped(
                self.doc.editor.document(),
                self.canvas_area,
                clip,
                &self.view,
                ctx.pixels_per_point(),
            );
            // restored windows of this canvas keep their tiles too
            self.doc.tiles.track_main_views(region, &self.extra_regions);
        }
        let preview = layer_preview(
            self.doc.drag.move_drag(),
            &self.doc.transform,
            &self.doc.grad,
        )
        .is_some();
        let dragging = self.doc.drag.move_drag().is_some()
            || self.doc.grad.as_ref().is_some_and(|g| g.dragging)
            || ctx.input(|i| i.pointer.any_down());
        let busy = throttle_aux_refresh(self.doc.transform.as_ref(), dragging);
        let work = crate::gpu_display::Work::of(preview);
        self.doc.tiles.defer_navigator = self.ui_cfg.show_navigator
            && self.ui_cfg.rendering != crate::ui::config::Rendering::Cpu
            && !self.gpu_display.aux_refresh_due(busy, work);
        if self.ui_cfg.rendering == crate::ui::config::Rendering::Cpu
            || ctx.viewport_id() != egui::ViewportId::ROOT
        {
            self.refresh_cpu_tiles(ctx, clip);
        }
        if self.doc.editor.take_selection_dirty() {
            self.doc
                .ants
                .invalidate(self.doc.editor.document().selection_arc());
            ctx.request_repaint();
        }
        if self.doc.ants.poll() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    /// Bring the CPU tiles up to date (timed for "自动").
    fn refresh_cpu_tiles(&mut self, ctx: &egui::Context, clip: Rect) {
        let preview = super::navigator::display_preview(
            self.doc.drag.stroke(),
            self.filter.as_ref(),
            layer_preview(
                self.doc.drag.move_drag(),
                &self.doc.transform,
                &self.doc.grad,
            ),
        );
        let doc = self.doc.editor.document();
        let region = crate::canvas::ViewRegion::clipped(
            doc,
            self.canvas_area,
            clip,
            &self.view,
            ctx.pixels_per_point(),
        );
        let extra = if ctx.viewport_id() == egui::ViewportId::ROOT {
            self.extra_regions.as_slice()
        } else {
            &[]
        };
        let tiles = self.doc.tiles.ensure_views(
            ctx,
            self.doc.editor.document(),
            self.doc.editor.state_id(),
            preview.as_ref(),
            region,
            extra,
        );
        // a filter preview is not a redraw either side could do; the frame's
        // cost is charged when eframe reports it (`GpuDisplay::end_frame`)
        if self.filter.is_none() && ctx.viewport_id() == egui::ViewportId::ROOT {
            let work = crate::gpu_display::Work::of(preview.is_some());
            self.gpu_display.record_cpu(work, tiles);
        }
    }

    pub(super) fn canvas(&mut self, ui: &mut egui::Ui) {
        if self.active_view_hidden() {
            // When every view is hidden, the view area stays empty until a tab
            // shows a view again, as in SAI 2.
            let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
            self.canvas_area = area;
            ui.painter()
                .rect_filled(area, 0.0, crate::ui::theme::CANVAS_OUTSIDE);
            return;
        }
        let (area, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.canvas_area = area;
        if self.auto_fit && (area.size() - self.last_area_size).length() > 0.5 {
            self.needs_fit = true;
        }
        self.last_area_size = area.size();
        let doc_size = (
            self.doc.editor.document().width,
            self.doc.editor.document().height,
        );
        if doc_size != self.last_doc_size {
            // canvas rotated or resized
            self.last_doc_size = doc_size;
            self.request_fit();
        }
        if self.needs_fit && area.is_positive() {
            self.view.fit_with_margin(
                area,
                doc_size.0,
                doc_size.1,
                self.ui_cfg.fit_margin.clamp(0.0, 1000.0),
            );
            self.needs_fit = false;
        }
        if let Some(z) = self.pending_zoom.take() {
            self.view.set_zoom(area, z);
        }
        let started = std::time::Instant::now();
        let clip = if self.views_maximized {
            area
        } else {
            ui.clip_rect()
        };
        self.sync_visible_textures(ui.ctx(), clip);
        self.canvas_input(ui, area, &resp, true);
        let owns_input = self.doc.canvas_gesture == Some(ui.ctx().viewport_id());
        if owns_input && resp.double_clicked() && self.doc.transform.is_some() {
            self.finish_transform(true);
        }
        if owns_input
            && resp.double_clicked()
            && self.doc.sel_drag.as_ref().is_some_and(|d| d.polygon)
        {
            self.finish_selection();
        }
        self.update_previews(ui.ctx());
        self.update_gradient_preview(ui.ctx());
        // Up to date after the previews marked their tiles: just refreshed
        // for the navigator, or e.g. panning over a canvas drawn whole.
        self.gpu_display.cpu_current = self.doc.tiles.is_current();
        let preview_layer = layer_preview(
            self.doc.drag.move_drag(),
            &self.doc.transform,
            &self.doc.grad,
        )
        .map(|p| p.layer);
        self.gpu_display.kept = match preview_layer {
            Some(layer) if self.ui_cfg.rendering != crate::ui::config::Rendering::Cpu => {
                self.doc.tiles.shared_cache(
                    self.doc.editor.document(),
                    self.doc.editor.state_id(),
                    layer,
                )
            }
            _ => None,
        };
        if self.views_maximized {
            self.gpu_display.prepare(
                ui.ctx(),
                self.doc.editor.document(),
                area,
                &self.view,
                layer_preview(
                    self.doc.drag.move_drag(),
                    &self.doc.transform,
                    &self.doc.grad,
                )
                .as_ref(),
                self.filter.is_some(),
            );
        } else {
            // restored windows show the CPU tiles (the GPU serves one view)
            self.gpu_display.active = false;
        }
        if !self.gpu_display.active {
            self.refresh_cpu_tiles(ui.ctx(), clip);
        }
        if self.gpu_display.active
            && let Some(s) = self.doc.drag.stroke()
        {
            let preview = s.builder.preview(s.layer);
            self.gpu_display.show_cpu_tiles(
                &self.doc.tiles,
                preview.tiles.keys().chain(preview.mask.keys()).copied(),
            );
        }
        if let Some(log) = &mut self.frame_log {
            log.record(started, self.gpu_display.active);
        }
        self.paint_canvas(ui, area, true);
        self.paint_text_edit(ui, area);
        self.canvas_cursor(ui, area, &resp);
    }

    /// The document, selection and stroke overlays are identical in every view.
    pub(super) fn paint_canvas(&mut self, ui: &egui::Ui, area: Rect, main_view: bool) {
        let painter = ui.painter_at(area);
        let doc = self.doc.editor.document();
        if main_view && self.gpu_display.active {
            let shown = self.gpu_display.shown();
            self.doc
                .tiles
                .paint_with(&painter, area, &self.view, doc, shown);
        } else {
            self.doc.tiles.paint(&painter, area, &self.view, doc);
        }

        let time = ui.input(|i| i.time);
        let mut animate = false;
        // SAI clears the old outline at press for a replacement marquee.
        // Sumi keeps the committed mask until release to preserve one undo step.
        let replacing = self
            .doc
            .sel_drag
            .as_ref()
            .is_some_and(|d| d.shape != SelShape::Lasso && d.combine == Combine::Replace);
        if self.show_selection
            && !replacing
            && self.doc.transform.is_none()
            && !self.doc.ants.is_empty()
        {
            let offset = self.doc.drag.move_drag().map_or(Vec2::ZERO, |d| {
                Vec2::new(d.offset.0 as f32, d.offset.1 as f32)
            });
            self.doc
                .ants
                .paint(&painter, area, &self.view, offset, time);
            animate = true;
        }
        if let Some(z) = &self.zoom_drag
            && z.dragging
            && z.mode == tools_store::DragZoom::Box
            && self.doc.canvas_gesture == Some(ui.ctx().viewport_id())
        {
            let rect = Rect::from_two_pos(z.start, z.end);
            painter.rect_stroke(
                rect,
                0.0,
                Stroke::new(2.0, Color32::BLACK),
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, Color32::WHITE),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(d) = &self.doc.sel_drag {
            d.paint(&painter, area, &self.view, time);
            animate = true;
        }
        self.paint_gradient_line(&painter, area, &self.view);
        if main_view {
            if let Some(t) = &self.doc.transform {
                t.paint(&painter, area, &self.view);
            }
            self.paint_shape(&painter, area);
            let ctrl = ui.input(|i| i.modifiers.command);
            self.paint_guides(&painter, area, ctrl);
            // Temporarily disabling symmetry keeps the grid and perspective ruler hidden, as in SAI 2.
            if self.doc.editor.document().active_symmetry_ruler().is_none() {
                self.paint_perspective_ruler(&painter, area);
                self.paint_grids(&painter, area);
            }
            self.paint_pen_overlay(&painter, area, ctrl);
        }
        if let Some(st) = self
            .doc
            .drag
            .stroke()
            .filter(|st| st.target == Target::Selection)
        {
            // the selection pen's stroke while it is drawn
            let w = (self.brush().size * self.view.zoom).max(1.0);
            let color = if self.tool.selection_pen() == Some(true) {
                Color32::from_rgba_unmultiplied(255, 80, 80, 110)
            } else {
                Color32::from_rgba_unmultiplied(80, 120, 255, 110)
            };
            let pts: Vec<Pos2> = st
                .points
                .iter()
                .map(|p| self.view.to_screen(area, Pos2::new(p.x, p.y)))
                .collect();
            for p in &pts {
                painter.circle_filled(*p, w / 2.0, color);
            }
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], Stroke::new(w, color));
            }
        }
        if animate {
            ui.ctx().request_repaint_after(Duration::from_millis(80));
        }
    }

    pub(super) fn canvas_cursor(&mut self, ui: &egui::Ui, area: Rect, resp: &egui::Response) {
        let painter = ui.painter_at(area);
        if let Some(pos) = resp.hover_pos() {
            let c = self.view.to_canvas(area, pos);
            self.doc.cursor_canvas = Some(c);
            // Sumi displays the confirmed cursor-info toggle beside the pointer.
            if self.show_cursor_info {
                let text = format!("X {}   Y {}", c.x.floor() as i32, c.y.floor() as i32);
                let galley = painter.layout_no_wrap(
                    text,
                    egui::FontId::monospace(self.metrics.font),
                    Color32::BLACK,
                );
                let corner =
                    (pos + egui::vec2(16., 18.)).min(area.max - galley.size() - egui::vec2(3., 3.));
                painter.rect_filled(
                    Rect::from_min_size(corner, galley.size()).expand(2.),
                    0.,
                    Color32::from_white_alpha(230),
                );
                painter.galley(corner, galley, Color32::BLACK);
            }
            let ctx = ui.ctx();
            if let Some(t) = &self.doc.transform {
                let h = match t.drag {
                    Some((h, _)) => h,
                    None => t.hit_test(c, HANDLE_RADIUS / self.view.zoom),
                };
                ctx.set_cursor_icon(Transform::cursor(h));
            } else if self.tool.canvas() == Some(CanvasTool::Move)
                || self.doc.drag.move_drag().is_some()
                || ui.input(|i| self.canvas_modifiers(i.modifiers).command && !i.modifiers.alt)
            {
                ctx.set_cursor_icon(egui::CursorIcon::Move);
            } else if self.tool.canvas() == Some(CanvasTool::Zoom) {
                ctx.set_cursor_icon(
                    if self.tool_gestures.zoom_click == tools_store::ClickZoom::Out {
                        egui::CursorIcon::ZoomOut
                    } else {
                        egui::CursorIcon::ZoomIn
                    },
                );
            } else if self.tool.canvas() == Some(CanvasTool::Hand) {
                ctx.set_cursor_icon(if ui.input(|i| i.pointer.primary_down()) {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                });
            } else if self.tool.canvas().is_some() {
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            } else {
                // brush outline under the pointer (窗口 → 画笔工具显示画笔大小圆形)
                if self.ui_cfg.size_circle {
                    let (center, radius) = self.brush_circle(area, pos);
                    let radius = radius.max(1.0);
                    painter.circle_stroke(
                        center,
                        radius,
                        Stroke::new(2.0, Color32::from_white_alpha(140)),
                    );
                    painter.circle_stroke(
                        center,
                        radius,
                        Stroke::new(1.0, Color32::from_black_alpha(200)),
                    );
                }
                if self.ui_cfg.dot_cursor {
                    // 画笔工具使用圆点光标: a small dot instead of the cross
                    let p = pos.round();
                    painter.rect_filled(
                        Rect::from_center_size(p, egui::vec2(3.0, 3.0)),
                        0.0,
                        Color32::WHITE,
                    );
                    painter.rect_filled(
                        Rect::from_center_size(p, egui::vec2(1.0, 1.0)),
                        0.0,
                        Color32::BLACK,
                    );
                    ctx.set_cursor_icon(egui::CursorIcon::None);
                } else {
                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                }
            }
        } else {
            self.doc.cursor_canvas = None;
        }
    }
}

/// The stationary preview can still be computing after the pointer is up.
fn throttle_aux_refresh(transform: Option<&Transform>, dragging: bool) -> bool {
    transform.map_or(dragging, |t| t.preview_fast || !t.preview_settled())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xform::{Handle, Preview};
    use sumi_core::tile::Tile;

    #[test]
    fn consecutive_previews_upload_only_changed_tiles_and_cancel_in_full() {
        let mut doc = Document::new(1024, 256, None).unwrap();
        let id = doc.layers[0].id;
        let paint = Tile::filled([0.2, 0.3, 0.4, 0.5]);
        let keys = [(0, 0), (1, 0), (2, 0), (3, 0)];
        for i in 1..12 {
            let mut layer = sumi_core::Layer::new(id + i, "above");
            layer.props.opacity = 0.12;
            layer.tiles.extend(keys.map(|k| (k, paint.clone())));
            doc.layers.push(layer);
        }
        let ctx = egui::Context::default();
        let mut cpu = TileTextures::default();
        let mut gpu = crate::gpu_display::GpuDisplay::new(None);
        let mut current = None;
        let mut stale = HashSet::new();
        let frame = |last: u16| {
            let mut tiles = std::collections::HashMap::from(keys.map(|k| (k, paint.clone())));
            tiles
                .get_mut(&(3, 0))
                .unwrap()
                .raw_mut()
                .last_mut()
                .unwrap()[2] = last;
            Preview::from_tiles(id, &tiles, keys.into())
        };
        for (next, count) in [
            (Some(frame(10)), 4),
            (Some(frame(20)), 1),
            (Some(frame(20)), 0),
            (None, 4),
        ] {
            let damage = Preview::replace(&doc, &mut current, next);
            assert_eq!(damage.len(), count);
            redraw_preview_tiles(&ctx, &doc, id, &mut stale, &mut cpu, &mut gpu, damage);
            let overlay = current.as_ref().map(Preview::as_stroke_preview);
            assert_eq!(
                cpu.ensure_whole_fixture(&ctx, &doc, 0, overlay.as_ref()),
                count
            );
            let delta = ctx.tex_manager().write().take_delta();
            // Count only the canvas textures. egui also uploads its initial
            // font atlas when the texture manager is first used.
            let uploads = keys
                .iter()
                .filter_map(|k| cpu.texture(k))
                .filter_map(|tex| delta.set.get(&tex.id()))
                .map(|updates| updates.len())
                .sum::<usize>();
            assert_eq!(uploads, count);
        }
    }

    #[test]
    fn preview_damage_tracks_masks_and_replacements_even_when_pixels_are_shared() {
        let mut doc = Document::new(1024, 256, None).unwrap();
        let id = doc.layers[0].id;
        let blanks = |keys| Preview::from_tiles(id, &Default::default(), keys);
        let mut current = Some(blanks([(0, 0), (1, 0), (2, 0)].into()));
        let mut next = blanks([(1, 0), (2, 0), (3, 0)].into());
        let view = next.as_stroke_preview();
        assert!(view.tiles[&(1, 0)].shares_pixels(&view.tiles[&(2, 0)]));
        next.add_mask(Default::default(), [(1, 0)]);
        assert_eq!(
            Preview::replace(&doc, &mut current, Some(next)),
            [(0, 0), (1, 0), (3, 0)].into()
        );
        doc.layers[0].props.fringe = Some(sumi_core::layer::Fringe {
            kind: "watr".into(),
            width: 2,
            strength: 100,
        });
        let keys: HashSet<_> = [(1, 0), (2, 0), (3, 0)].into();
        assert_eq!(
            Preview::replace(&doc, &mut current, Some(blanks(keys.clone()))),
            keys
        );
    }

    #[test]
    fn settled_transform_bypasses_auxiliary_view_throttle() {
        let mut t = Transform::new(1, (0, 0, 16, 16));
        t.preview = Some(Preview::default());
        t.drag = Some((Handle::Move, Pos2::ZERO));
        t.preview_fast = true;
        assert!(throttle_aux_refresh(Some(&t), true));
        t.drag = None;
        t.still_pending = true;
        assert!(throttle_aux_refresh(Some(&t), false));
        t.preview_fast = false;
        assert!(throttle_aux_refresh(Some(&t), false));
        t.still_pending = false;
        assert!(!throttle_aux_refresh(Some(&t), false));
        assert!(!throttle_aux_refresh(Some(&t), true));
    }

    #[test]
    fn fringe_neighbor_is_redrawn_with_and_without_the_preview() {
        let mut doc = Document::new(512, 16, None).unwrap();
        let layer = &mut doc.layers[0];
        let id = layer.id;
        layer.props.fringe = Some(sumi_core::layer::Fringe {
            kind: "watr".into(),
            width: 4,
            strength: 100,
        });
        let paint = Tile::filled([0.25, 0.25, 0.25, 1.0]);
        layer
            .tiles
            .extend([((0, 0), paint.clone()), ((1, 0), paint)]);
        let preview = Preview::from_tiles(id, &Default::default(), HashSet::from([(0, 0)]));
        let overlay = preview.as_stroke_preview();
        let neighbor = (1, 0);
        assert!(!overlay.tiles.contains_key(&neighbor));
        let first_pixel = |preview| {
            let rgba = doc.render_tile_rgba8(neighbor, preview);
            Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3])
        };
        let original = first_pixel(None);
        let with_fringe = first_pixel(Some(&overlay));
        assert_ne!(original, with_fringe);

        let ctx = egui::Context::default();
        let mut cpu = TileTextures::default();
        let mut gpu = crate::gpu_display::GpuDisplay::new(None);
        cpu.ensure_whole_fixture(&ctx, &doc, 0, None);
        assert_eq!(cpu.uploaded_first_pixel(&ctx, neighbor), Some(original));
        gpu.pixels.insert(neighbor, vec![]);
        let mut stale = HashSet::new();
        redraw_preview_tiles(
            &ctx,
            &doc,
            id,
            &mut stale,
            &mut cpu,
            &mut gpu,
            preview.touched.clone(),
        );
        assert_eq!(cpu.ensure_whole_fixture(&ctx, &doc, 0, Some(&overlay)), 2);
        assert_eq!(cpu.uploaded_first_pixel(&ctx, neighbor), Some(with_fringe));
        assert!(!gpu.pixels.contains_key(&neighbor));

        stale.extend(preview.touched);
        let mut editor = Editor::new(doc);
        editor.take_dirty();
        gpu.pixels.insert(neighbor, vec![]);
        gpu.invalidate(&cpu.invalidate_document(&mut editor, &mut stale));
        assert!(!gpu.pixels.contains_key(&neighbor));
        assert_eq!(
            cpu.ensure_whole_fixture(&ctx, editor.document(), editor.state_id(), None),
            2
        );
        assert_eq!(cpu.uploaded_first_pixel(&ctx, neighbor), Some(original));
    }
}
