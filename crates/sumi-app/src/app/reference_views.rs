//! A floating view (SAI 2's View_NewFloating) opens in its own top-level
//! window and shares the document's editor, gestures and tile textures.
//! Docked views of the same document are tabs in the main window (`App::new_view`).
use super::{App, CanvasTool, DragSlot};
use crate::canvas::View;
use crate::i18n::{tr, trf};
use eframe::egui::{
    self, Key, KeyboardShortcut, Modifiers, Rect, Sense, ViewportBuilder, ViewportId,
};

pub(crate) struct ReferenceView {
    id: u64,
    /// The document slot shown (not a view-selector index).
    pub(crate) document: usize,
    pub(crate) view: View,
    pub(crate) area: Rect,
    pub(crate) needs_fit: bool,
}

impl ReferenceView {
    pub(super) fn close_for_document(
        views: &mut Vec<Self>,
        document: usize,
        tiles: &mut crate::canvas::TileTextures,
    ) {
        views.retain(|view| {
            if view.document == document {
                tiles.forget_view(view.viewport_id());
                false
            } else {
                true
            }
        });
    }

    fn swap_navigation(&mut self, view: &mut View, needs_fit: &mut bool) {
        std::mem::swap(&mut self.view, view);
        std::mem::swap(&mut self.needs_fit, needs_fit);
    }

    pub(crate) fn viewport_id(&self) -> ViewportId {
        ViewportId::from_hash_of(("sumi-reference", self.id))
    }
}

impl App {
    pub(super) fn selftest_reference_shortcuts(&mut self) -> bool {
        fn key(key: Key, pressed: bool) -> egui::Event {
            egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }
        }
        let ctx = egui::Context::default();
        let mut reference = ReferenceView {
            id: u64::MAX,
            document: self.active_doc(),
            view: View::default(),
            area: self.canvas_area,
            needs_fit: false,
        };
        let viewport = reference.viewport_id();
        let frame = |app: &mut App, reference: &mut ReferenceView, time, events| {
            let mut input = egui::RawInput {
                time: Some(time),
                viewport_id: viewport,
                events,
                ..Default::default()
            };
            input.viewports.insert(
                viewport,
                egui::ViewportInfo {
                    parent: Some(ViewportId::ROOT),
                    ..Default::default()
                },
            );
            ctx.run_pass(input, |ctx| app.reference_shortcuts(ctx, reference, true))
                .drop_without_applying_deltas();
        };
        self.set_brush_tool(sumi_core::ToolKind::Pencil);
        let main_mirror = self.view.mirror;
        frame(
            self,
            &mut reference,
            1.0,
            vec![key(Key::E, true), key(Key::H, true)],
        );
        let switched = reference.view.mirror && self.tool.brush() == sumi_core::ToolKind::Eraser;
        ctx.run_pass(
            egui::RawInput {
                time: Some(1.1),
                ..Default::default()
            },
            |ctx| self.update_shortcut_state(ctx),
        )
        .drop_without_applying_deltas();
        let retained = reference.view.mirror
            && self.tool.brush() == sumi_core::ToolKind::Eraser
            && self.view.mirror == main_mirror;
        frame(
            self,
            &mut reference,
            1.4,
            vec![key(Key::E, false), key(Key::H, false)],
        );
        switched
            && retained
            && !reference.view.mirror
            && self.tool.brush() == sumi_core::ToolKind::Pencil
            && self.view.mirror == main_mirror
    }

    pub(crate) fn selftest_reference_preview(&self) {
        let preview = self.doc.drag.stroke().map(|s| s.builder.preview(s.layer));
        let pixels = self
            .doc
            .editor
            .document()
            .render_tile_rgba8((0, 0), preview.as_ref());
        let at = (40 * 256 + 40) * 4;
        crate::selftest::check(
            "floating stroke has a shared live preview",
            preview.is_some() && pixels[at..at + 3] != [255, 255, 255],
            "uncommitted stroke rendered through the document",
        );
    }

    /// SAI View_NewFloating: a native floating viewport on the active
    /// document. (View_New adds a docked view instead, `App::new_view`.)
    pub(crate) fn new_reference_view(&mut self) {
        let id = self.next_reference_view;
        self.next_reference_view += 1;
        self.reference_views.push(ReferenceView {
            id,
            document: self.active_doc(),
            view: View::default(),
            area: Rect::NOTHING,
            needs_fit: true,
        });
    }

    /// Close floating view `index` (from the view selector), as closing
    /// its window does.
    pub(crate) fn close_reference_view(&mut self, index: usize) {
        let reference = self.reference_views.remove(index);
        if reference.document == self.active_doc() {
            self.doc.tiles.forget_view(reference.viewport_id());
            self.release_canvas_input(reference.viewport_id());
        }
    }

    pub(super) fn main_view_tool(&self) -> bool {
        self.doc.transform.is_some()
            || self.pen_active()
            || matches!(
                self.tool.canvas(),
                Some(CanvasTool::Text | CanvasTool::Shape)
            )
    }

    pub(super) fn show_reference_views(&mut self, ctx: &egui::Context) {
        let mut views = std::mem::take(&mut self.reference_views);
        views.retain_mut(|reference| {
            let active = reference.document == self.active_doc();
            let name = self.doc_status(reference.document).0;
            let title = if active {
                trf("视图 – {name}", &[("name", &name)])
            } else {
                trf("视图 – {name}（非当前画布 · 只读）", &[("name", &name)])
            };
            let mut open = true;
            ctx.show_viewport_immediate(
                reference.viewport_id(),
                ViewportBuilder::default()
                    .with_title(&title)
                    .with_inner_size([480.0, 360.0])
                    .with_min_inner_size([160.0, 120.0]),
                |ui, _class| {
                    ui.horizontal(|ui| {
                        if ui.button(tr("适合窗口")).clicked() {
                            reference.needs_fit = true;
                        }
                        ui.label(tr("滚轮缩放 · 中键/空格拖动 · H 镜像"));
                    });
                    if active && self.main_view_tool() {
                        ui.label(tr("当前工具请在主视图中编辑"));
                    }
                    let (area, response) =
                        ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
                    reference.area = area;
                    let doc = self.doc_render_source(reference.document).0;
                    if reference.needs_fit && area.is_positive() {
                        reference.view.fit(area, doc.width, doc.height);
                        reference.needs_fit = false;
                    }
                    let painter = ui.painter_at(area);
                    painter.rect_filled(area, 0.0, crate::ui::theme::CANVAS_OUTSIDE);
                    if active {
                        self.reference_canvas(ui, reference, &response);
                    } else {
                        // Inactive documents keep their own editor parked; navigation
                        // is safe, but their pointer must never reach the active editor.
                        self.reference_shortcuts(ui.ctx(), reference, false);
                        if response.hovered() {
                            ui.input(|i| {
                                if let Some(pos) = i.pointer.hover_pos() {
                                    reference.view.zoom_at(
                                        area,
                                        pos,
                                        (i.smooth_scroll_delta.y * 0.002).exp(),
                                    );
                                }
                            });
                        }
                        if response.dragged_by(egui::PointerButton::Middle)
                            || (response.dragged_by(egui::PointerButton::Primary)
                                && ui.input(|i| i.key_down(Key::Space)))
                        {
                            reference.view.offset += response.drag_delta();
                        }
                        if let Some(parked) = &mut self.docs[reference.document] {
                            parked.sync_parked_view(ui.ctx(), area, &reference.view);
                        }
                        let (doc, tiles) = self.doc_render_source(reference.document);
                        tiles.paint(&painter, area, &reference.view, doc);
                    }
                    open = !ui.ctx().input(|i| i.viewport().close_requested());
                },
            );
            if !open && active {
                self.doc.tiles.forget_view(reference.viewport_id());
                self.release_canvas_input(reference.viewport_id());
                ctx.request_repaint();
            }
            open
        });
        self.reference_views = views;
    }

    fn reference_canvas(
        &mut self,
        ui: &egui::Ui,
        reference: &mut ReferenceView,
        response: &egui::Response,
    ) {
        // Existing tools read App.view (including ruler snapping and hit radii).
        // Lend them this viewport's geometry for input and drawing, then restore
        // the main view's navigation state. The editor and previews stay shared.
        reference.swap_navigation(&mut self.view, &mut self.needs_fit);
        let area = reference.area;
        let main_area = std::mem::replace(&mut self.canvas_area, area);
        let main_scale = std::mem::replace(
            &mut self.doc.grids.pixels_per_point,
            ui.ctx().pixels_per_point(),
        );
        let auto_fit = self.auto_fit;
        let had_input = ui.input(|i| !i.events.is_empty());
        if self.mcp_running() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.stop_mcp();
        }
        self.update_shortcut_state(ui.ctx());
        if self.text_edit.is_none()
            && !self.modal_open()
            && !self.menu.is_open()
            && !ui.ctx().egui_wants_keyboard_input()
        {
            self.run_reference_keymap(ui.ctx(), true);
            let consume = |modifiers, key| {
                ui.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
            };
            // The old Ctrl+Shift+Z fallback remains available; keymap entries
            // above own their configured chords, including Ctrl+Y and Ctrl+Z.
            if consume(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) {
                self.redo();
            }
            if !self.main_view_tool() {
                if consume(Modifiers::NONE, Key::Enter) {
                    if self.doc.grad.as_ref().is_some_and(|g| !g.dragging) {
                        self.finish_gradient(true);
                    } else if self.doc.sel_drag.as_ref().is_some_and(|d| d.polygon) {
                        self.finish_selection();
                    }
                }
                if consume(Modifiers::NONE, Key::Escape) && !self.busy() {
                    self.finish_gradient(false);
                    self.doc.sel_drag = None;
                }
            }
        }
        self.sync_textures(ui.ctx());
        self.canvas_input(ui, area, response, false);
        if self.doc.canvas_gesture == Some(ui.ctx().viewport_id())
            && response.double_clicked()
            && self.doc.sel_drag.as_ref().is_some_and(|d| d.polygon)
        {
            self.finish_selection();
        }
        self.update_previews(ui.ctx());
        self.update_gradient_preview(ui.ctx());
        self.sync_textures(ui.ctx());
        self.paint_canvas(ui, area, false);
        if !self.main_view_tool() {
            self.canvas_cursor(ui, area, response);
        }
        if ui.ctx().input(|i| i.viewport().close_requested()) {
            self.cancel_shortcut_viewport_holds();
        }
        self.auto_fit = auto_fit;
        self.doc.grids.pixels_per_point = main_scale;
        self.canvas_area = main_area;
        reference.swap_navigation(&mut self.view, &mut self.needs_fit);
        self.reset_shortcut_viewport();
        if had_input {
            // Shortcuts consume key events before canvas_input sees them.
            ui.ctx().request_repaint_of(ViewportId::ROOT);
        }
    }

    fn reference_shortcuts(
        &mut self,
        ctx: &egui::Context,
        reference: &mut ReferenceView,
        editable: bool,
    ) {
        reference.swap_navigation(&mut self.view, &mut self.needs_fit);
        let main_area = std::mem::replace(&mut self.canvas_area, reference.area);
        if self.mcp_running() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.stop_mcp();
        }
        self.update_shortcut_state(ctx);
        if self.text_edit.is_none()
            && !self.modal_open()
            && !self.menu.is_open()
            && !ctx.egui_wants_keyboard_input()
        {
            self.run_reference_keymap(ctx, editable);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.cancel_shortcut_viewport_holds();
        }
        self.canvas_area = main_area;
        reference.swap_navigation(&mut self.view, &mut self.needs_fit);
        self.reset_shortcut_viewport();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(id: u64, document: usize) -> ReferenceView {
        ReferenceView {
            id,
            document,
            view: View::default(),
            area: Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(16., 16.)),
            needs_fit: false,
        }
    }

    #[test]
    fn closing_floating_views_releases_their_overview_textures() {
        use crate::canvas::{TileTextures, ViewRegion};
        let ctx = egui::Context::default();
        let doc = sumi_core::Document::new(16, 16, None).unwrap();
        let mut tiles = TileTextures::default();
        let mut views = vec![reference(1, 0), reference(2, 1), reference(3, 0)];
        let allocations = || ctx.tex_manager().read().num_allocated();
        let before = allocations();
        for view in &views {
            let region = ViewRegion::new(&doc, view.area, &view.view, 1.);
            tiles.ensure_reduced(&ctx, &doc, 0, None, region, Some(view.viewport_id()));
        }
        assert_eq!(allocations(), before + 3);
        ReferenceView::close_for_document(&mut views, 0, &mut tiles);
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].document, 1);
        assert_eq!(allocations(), before + 1);
    }

    #[test]
    fn floating_fit_request_stays_with_its_view() {
        let mut floating = reference(1, 0);
        let mut main = View::default();
        let mut main_fit = false;
        floating.swap_navigation(&mut main, &mut main_fit);
        main_fit = true;
        floating.swap_navigation(&mut main, &mut main_fit);
        assert!(floating.needs_fit);
        assert!(!main_fit);
    }
}
