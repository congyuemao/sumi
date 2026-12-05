use std::f32::consts::PI;

use eframe::egui;
use sumi_core::Command;

use super::{Act, GroupStep, Show, ToolPick, ZOOM_STEPS};
use crate::app::settings::file_viewer::Destination;
use crate::app::{App, CanvasSizeDialog, GrowDialog, ImageSizeDialog, Pending};
use crate::i18n::{tr, trf};

impl Act {
    /// Commands for the current document, refused while its view is
    /// hidden (minimized).
    pub(crate) fn edits_document(&self) -> bool {
        matches!(
            self,
            Self::Undo
                | Self::UndoBatch
                | Self::Redo
                | Self::RedoBatch
                | Self::Cut
                | Self::Copy
                | Self::Paste
                | Self::PasteKeep
                | Self::SelectAll
                | Self::ImageSize
                | Self::CanvasSize
                | Self::TrimCanvas
                | Self::EditCanvasColor
                | Self::CanvasBackground(_)
                | Self::FlipCanvas(_)
                | Self::RotateCanvas(_)
                | Self::NewLayer
                | Self::NewFolder
                | Self::NewPenLayer
                | Self::NewPerspectiveRuler(_)
                | Self::NewGrid(_)
                | Self::GridSnap(_)
                | Self::GridShift(..)
                | Self::Rasterize
                | Self::DuplicateLayer
                | Self::DeleteLayer
                | Self::ClearLayer
                | Self::TransferDown
                | Self::MergeDown
                | Self::MergeVisible
                | Self::Flatten
                | Self::Fill
                | Self::LuminanceToOpacity
                | Self::EffectColor(_)
                | Self::ToggleRuler
                | Self::RulerKind(_)
                | Self::LockPivot
                | Self::ResetRuler
                | Self::AlignPivot(_)
                | Self::FitGridPlane(_)
                | Self::ResetPerspective
                | Self::NewSymmetryRuler
                | Self::MaterializeSymmetry
                | Self::FreeTransform
                | Self::FlipLayer(_)
                | Self::RotateLayer(_)
                | Self::SelectPen(_)
                | Self::ClearPenSelection
                | Self::Deselect
                | Self::InvertSelection
                | Self::GrowDialog(_)
                | Self::FeatherDialog
                | Self::GrowOne(_)
                | Self::Filter(_)
                | Self::LayerProps
                | Self::ToggleVisibility
                | Self::ShowAlone
                | Self::MarkVisibility
                | Self::ToggleMarkedVisibility
                | Self::ShowMarkedAlone
                | Self::RaiseLayer(_)
                | Self::LayerToEnd(_)
                | Self::StepActive(_)
                | Self::Nudge(..)
        )
    }
}

impl App {
    /// The document's name as the view list and title show it.
    pub fn doc_name(&self) -> String {
        self.doc
            .file
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| self.doc.doc_title.clone())
            .unwrap_or_else(|| trf("新建画布{n}", &[("n", &1)]))
    }

    /// Zoom one step of SAI's zoom list up or down from the current zoom.
    pub fn zoom_step(&mut self, up: bool) {
        let z = self.view.zoom;
        let next = if up {
            ZOOM_STEPS.iter().copied().find(|&s| s > z * 1.001)
        } else {
            ZOOM_STEPS.iter().rev().copied().find(|&s| s < z * 0.999)
        };
        if let Some(n) = next {
            self.zoom_to(n);
        }
    }

    /// Run one action: from the menu, the key table or a built-in key.
    /// The rules on which actions may run when are the same for all.
    pub fn run_act(&mut self, act: Act, ctx: &egui::Context) {
        // A floating view has its own canvas; only the main window's view
        // can be hidden.
        if ctx.viewport_id() == egui::ViewportId::ROOT
            && self.active_view_hidden()
            && act.edits_document()
        {
            return;
        }
        self.finish_text(true);
        if self.mcp_running() && !act.allowed_during_mcp() {
            return;
        }
        if self.busy() && !act.safe_during_gesture() {
            return;
        }
        if self.route_viewer_export(&act, ctx) {
            return;
        }
        let area = self.canvas_area;
        let step = PI / 12.0;
        match act {
            Act::Mcp => self.set_mcp_enabled(!self.ui_cfg.mcp_enabled, ctx),
            Act::None => {}
            Act::SwitchDoc(index) => self.switch_doc(index),
            Act::CloseFile => self.request_close_file(),
            Act::CloseDoc => self.request_close_doc(self.active),
            Act::CloseAllViews => self.request_close_all_views(),
            Act::New => self.request(Pending::NewDocument),
            Act::ToggleFileViewer => self.ui_cfg.use_file_viewer = !self.ui_cfg.use_file_viewer,
            Act::Open | Act::OpenInViewer => {
                if self.ui_cfg.use_file_viewer || act == Act::OpenInViewer {
                    self.show_file_viewer(ctx, Destination::Open, None);
                } else {
                    self.request(Pending::Open);
                }
            }
            Act::FromClipboard => self.request(Pending::NewFromClipboard),
            Act::Recent(i) => {
                if let Some(p) = self.ui_cfg.recent.get(i).cloned() {
                    if p.is_file() {
                        self.request(Pending::OpenPath(p));
                    } else {
                        self.ui_cfg.recent.remove(i);
                        self.status = trf("⚠ 文件不存在：{path}", &[("path", &p.display())]);
                    }
                }
            }
            Act::ClearRecent => self.ui_cfg.recent.clear(),
            Act::Save | Act::SaveAs | Act::SaveInViewer => {
                self.choose_save_path(ctx, &act, None);
            }
            Act::ExportSai2 => self.export_sai2(),
            Act::ExportBitmap(format) => {
                self.bitmap_export =
                    Some((format, self.doc.editor.document().background.is_none()));
            }
            Act::ExportJpeg => self.jpeg_export = Some((90, sumi_format::Subsampling::default())),
            Act::ExportPng => self.export_png(),
            Act::ExportPsd(big) => self.export_psd(big),
            Act::Recover => self.open_recover_dialog(),
            Act::Exit => self.request(Pending::Close),
            Act::Undo => self.undo(),
            Act::UndoBatch => self.history_batch(false),
            Act::RedoBatch => self.history_batch(true),
            Act::Redo => self.redo(),
            Act::Cut => self.cut(),
            Act::Copy => {
                self.copy();
            }
            Act::Paste => self.paste(false),
            Act::PasteKeep => self.paste(true),
            Act::SelectAll => self.select_all(),
            Act::ImageSize => {
                self.doc.image_dlg = Some(ImageSizeDialog::for_doc(self.doc.editor.document()))
            }
            Act::CanvasSize => {
                self.doc.canvas_dlg = Some(CanvasSizeDialog::for_doc(self.doc.editor.document()))
            }
            Act::TrimCanvas => {
                self.apply(Command::TrimCanvas);
            }
            Act::EditCanvasColor => self.edit_canvas_color(),
            Act::CanvasBackground(mode) => {
                let mut background = self.doc.editor.document().canvas_background();
                if background.mode != mode {
                    background.mode = mode;
                    self.apply(Command::SetCanvasBackground { background });
                }
            }
            Act::FlipCanvas(horizontal) => {
                self.apply(Command::FlipCanvas { horizontal });
            }
            Act::RotateCanvas(clockwise) => {
                self.apply(Command::RotateCanvas90 { clockwise });
            }
            Act::NewLayer => self.new_layer(),
            Act::NewFolder => self.new_folder(),
            Act::NewPenLayer => self.new_pen_layer(),
            Act::NewPerspectiveRuler(points) => self.new_perspective_ruler(points),
            Act::NewGrid(points) => self.new_grid_layer(points),
            Act::GridSnap(mode) => self.set_grid_snap(mode),
            Act::GridShift(axis, far) => self.shift_grid(axis, far),
            Act::Rasterize => {
                self.apply(Command::RasterizeLayer {
                    layer: self.doc.active_layer,
                });
            }
            Act::DuplicateLayer => self.duplicate_layer(),
            Act::DeleteLayer => {
                self.apply(Command::DeleteLayer {
                    layer: self.doc.active_layer,
                });
            }
            Act::ClearLayer => self.clear_layer(),
            Act::TransferDown => self.merge_down(true),
            Act::MergeDown => self.merge_down(false),
            Act::MergeVisible => self.merge_all(false),
            Act::Flatten => self.merge_all(true),
            Act::Fill => self.fill_layer(),
            Act::LuminanceToOpacity => {
                self.apply(Command::LuminanceToOpacity {
                    layer: self.doc.active_layer,
                });
            }
            Act::EffectColor(color) => {
                self.apply(Command::SetEffectColor { color });
            }
            Act::ToggleRuler => self.toggle_ruler(),
            Act::AssetFolder => self.choose_asset_folder(),
            Act::AssetManager => self.open_asset_manager(),
            Act::About => self.open_about(),
            Act::CreateAsset(kind) => self.open_asset_creation(kind),
            Act::KeysDialog => self.open_keys_dialog(),
            Act::ImportSaiTools => self.import_sai_tools(),
            Act::RulerKind(k) => self.set_ruler_kind(k),
            Act::IgnoreRuler => self.toggle_shortcut_ignore_ruler(),
            Act::LockPivot => self.doc.ruler.lock_pivot = !self.doc.ruler.lock_pivot,
            Act::AlignPivot(axis) => {
                if let Some((pivot, angle)) = self.ruler_alignment(axis) {
                    self.doc.ruler.pivot = pivot;
                    self.doc.ruler.angle = angle;
                    self.doc.ruler.lock_pivot = true;
                }
            }
            Act::FitGridPlane(plane) => self.fit_grid_plane(plane),
            Act::ResetPerspective => self.reset_perspective_ruler(),
            Act::ResetRuler => self.reset_ruler(),
            Act::NewSymmetryRuler => self.new_symmetry_ruler(),
            Act::IgnoreSymmetry => self.ignore_symmetry = !self.ignore_symmetry,
            Act::MaterializeSymmetry => self.materialize_symmetry(),
            Act::FreeTransform => self.toggle_transform(),
            Act::FlipLayer(horizontal)
                if self.selected_perspective_ruler().is_some()
                    || self.selected_symmetry_ruler().is_some() =>
            {
                self.apply(Command::FlipLayer {
                    layer: self.doc.active_layer,
                    horizontal,
                });
            }
            Act::RotateLayer(clockwise)
                if self.selected_perspective_ruler().is_some()
                    || self.selected_symmetry_ruler().is_some() =>
            {
                self.apply(Command::RotateLayer90 {
                    layer: self.doc.active_layer,
                    clockwise,
                });
            }
            Act::FlipLayer(horizontal) => self.flip_layer(horizontal),
            Act::RotateLayer(clockwise) => self.rotate_layer(clockwise),
            Act::SelectPen(strokes) => self.select_pen_by_mask(strokes),
            Act::ClearPenSelection => self.clear_pen_selection(),
            Act::Deselect => self.deselect(),
            Act::InvertSelection => self.invert_selection(),
            Act::ShowSelectionEdge => self.show_selection = !self.show_selection,
            Act::GrowDialog(grow) => self.doc.grow_dlg = Some(GrowDialog::new(grow)),
            Act::FeatherDialog => self.doc.grow_dlg = Some(GrowDialog::feather()),
            Act::GrowOne(grow) => self.grow_selection(1, grow),
            Act::NewDockedView => self.new_view(),
            Act::NewView => self.new_reference_view(),
            Act::OpenReferenceImage => self.choose_reference_images(),
            Act::ZoomIn => self.zoom_step(true),
            Act::ZoomOut => self.zoom_step(false),
            Act::RotateView(cw) => {
                self.view
                    .rotate_at(area, area.center(), if cw { step } else { -step });
                self.auto_fit = false;
            }
            Act::MirrorView => self.view.toggle_mirror(area),
            Act::Zoom100 => self.zoom_to(1.0),
            Act::Fit => self.request_fit(),
            Act::ResetPosition => self.reset_view_position(),
            Act::ResetAngle => {
                self.view.set_angle(area, 0.0);
            }
            Act::Show(s) => {
                let c = &mut self.ui_cfg;
                let flag = match s {
                    Show::Navigator => &mut c.show_navigator,
                    Show::Layers => &mut c.show_layers,
                    Show::Color => &mut c.show_color,
                    Show::Tools => &mut c.show_tools,
                    Show::QuickBar => &mut c.show_quick_bar,
                    Show::ViewTabs => &mut c.show_view_tabs,
                    Show::StatusBar => &mut c.show_status_bar,
                    Show::ScrollBars => &mut c.show_scroll_bars,
                    Show::Wheel => &mut c.show_wheel,
                    Show::Rgb => &mut c.show_rgb,
                    Show::Hsv => &mut c.show_hsv,
                    Show::MidBars => &mut c.show_mid_bars,
                    Show::Swatches => &mut c.show_swatches,
                    Show::Scratchpad => &mut c.show_scratchpad,
                    Show::BrushPreview => &mut c.show_brush_preview,
                };
                *flag = !*flag;
            }
            Act::Scale(s) => self.ui_cfg.scale = s,
            Act::SizeCircle => self.ui_cfg.size_circle = !self.ui_cfg.size_circle,
            Act::CursorInfo => self.show_cursor_info = !self.show_cursor_info,
            Act::DotCursor => self.ui_cfg.dot_cursor = !self.ui_cfg.dot_cursor,
            Act::SizeNumbersOnly => self.ui_cfg.size_numbers_only = !self.ui_cfg.size_numbers_only,
            Act::SizeListOnTop => self.ui_cfg.size_list_on_top = !self.ui_cfg.size_list_on_top,
            Act::AllPanels => self.ui_cfg.show_all_panels = !self.ui_cfg.show_all_panels,
            Act::FullScreen => self.toggle_fullscreen(ctx),
            Act::NavLayerRight => self.ui_cfg.nav_layer_right = !self.ui_cfg.nav_layer_right,
            Act::ColorToolRight => self.ui_cfg.color_tool_right = !self.ui_cfg.color_tool_right,
            Act::Detach(i) => self.ui_cfg.detached[i] = !self.ui_cfg.detached[i],
            Act::Settings => self.open_settings(),
            Act::Filter(k) => self.open_filter(k),
            Act::LayerProps => {
                self.open_layer_props(self.doc.active_layer);
            }
            Act::HsvMode(m) => self.ui_cfg.hsv_mode = m,
            Act::SwatchSize(s) => self.ui_cfg.set_swatch_size(s),
            Act::ZoomAtCursor(zoom_in) => {
                let at = ctx
                    .pointer_hover_pos()
                    .filter(|p| area.contains(*p))
                    .unwrap_or(area.center());
                self.view
                    .zoom_at(area, at, if zoom_in { 1.25 } else { 0.8 });
                self.auto_fit = false;
            }
            Act::ScrollView(dx, dy) => {
                self.view.offset += egui::vec2(f32::from(dx), f32::from(dy)) * 40.0;
                self.auto_fit = false;
            }
            Act::StepView(next) => {
                self.cancel_shortcut_holds();
                let count = self.doc_count();
                self.switch_doc((self.active + if next { 1 } else { count - 1 }) % count);
            }
            Act::BrushDensity(percent) => {
                self.brush_mut().density = (percent as f32 / 100.0).clamp(0.01, 1.0);
            }
            Act::BrushSize(bigger) => {
                let limit = self.brush_size_limit();
                let b = self.brush_mut();
                let f = if bigger { 1.15 } else { 1.0 / 1.15 };
                b.size = (b.size * f).clamp(0.5, limit);
            }
            Act::ToolGroup(step) => self.step_tool_group(step),
            Act::Tool(pick) => match pick {
                ToolPick::Brush(kind) => self.set_brush_tool(kind),
                ToolPick::Canvas(tool) => self.set_canvas_tool(tool),
                ToolPick::SelectionPen(eraser) => self.select_selection_pen(eraser),
                ToolPick::Custom(uid) => {
                    if let Some(i) = self.custom_index(uid) {
                        self.select_custom(i);
                    }
                }
            },
            Act::SwapColors => self.swap_colors(),
            Act::ToggleTransparent => self.toggle_transparent(),
            Act::LineMode => self.toggle_shortcut_line_mode(),
            Act::ToggleVisibility => self.toggle_layer_visibility(self.doc.active_layer),
            Act::ShowAlone => self.show_layer_alone(self.doc.active_layer),
            Act::MarkVisibility => self.mark_visibility(self.doc.active_layer),
            Act::ToggleMarkedVisibility => {
                if let Some(id) = self.marked_visibility_folder() {
                    self.toggle_layer_visibility(id);
                }
            }
            Act::ShowMarkedAlone => {
                if let Some(id) = self.marked_visibility_folder() {
                    self.show_layer_alone(id);
                }
            }
            Act::RaiseLayer(up) => crate::layers::raise_layer(self, up),
            Act::LayerToEnd(top) => self.layer_to_end(top),
            Act::StepActive(up) => self.step_active(up),
            Act::Nudge(dx, dy) => {
                let step = if ctx.input(|i| i.modifiers.shift) {
                    10
                } else {
                    1
                };
                if let Some(why) = self.movable() {
                    self.status = why.into();
                } else {
                    self.apply(Command::MovePixels {
                        layer: self.doc.active_layer,
                        dx: i32::from(dx) * step,
                        dy: i32::from(dy) * step,
                    });
                }
            }
        }
    }

    /// ToolGroup_*: the previous, next or n-th tab of the tool panel (the
    /// pen-layer tabs on a pen layer; shape layers have one set).
    fn step_tool_group(&mut self, step: GroupStep) {
        if self.shape_layer() {
            return;
        }
        let pen = self.pen_layer().is_some();
        let count = if pen { 3 } else { 4 + self.extra_sets.len() };
        let current = if pen { self.pen.tab } else { self.tool_ui.set }.min(count - 1);
        let next = match step {
            GroupStep::Prev => (current + count - 1) % count,
            GroupStep::Next => (current + 1) % count,
            GroupStep::Index(index) if index > 0 && index <= count => index - 1,
            GroupStep::Index(_) => return,
        };
        if pen {
            self.pen.tab = next;
        } else {
            self.tool_ui.set = next;
        }
    }

    pub fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
    }

    pub fn new_layer(&mut self) {
        if let Some(sumi_core::Outcome::LayerAdded { layer }) = self.apply(Command::AddLayer {
            name: None,
            above: Some(self.doc.active_layer),
            parent: None,
        }) {
            self.set_active(layer, false);
        }
    }

    pub fn new_pen_layer(&mut self) {
        if let Some(sumi_core::Outcome::LayerAdded { layer }) = self.apply(Command::AddPenLayer {
            name: None,
            above: Some(self.doc.active_layer),
            parent: None,
        }) {
            self.set_active(layer, false);
        }
    }

    pub fn new_folder(&mut self) {
        if let Some(sumi_core::Outcome::LayerAdded { layer }) = self.apply(Command::AddFolder {
            name: None,
            above: Some(self.doc.active_layer),
            parent: None,
            pass_through: false,
        }) {
            self.set_active(layer, false);
        }
    }

    /// 导出 → .psd / .psb: Photoshop layers (8 bits per channel). Things
    /// PSD cannot hold are listed in the status line.
    pub fn export_psd(&mut self, big: bool) {
        let ext = if big { "psb" } else { "psd" };
        let doc = self.doc.editor.document();
        if !big && doc.width.max(doc.height) > sumi_format::PSD_MAX_SIDE {
            self.status = trf(
                "⚠ PSD 最大 {max} 像素，请导出为 .psb",
                &[("max", &sumi_format::PSD_MAX_SIDE)],
            );
            return;
        }
        let Some(path) = self
            .file_dialog(true)
            .add_filter("Photoshop", &[ext])
            .set_file_name(format!("{}.{ext}", self.doc_name()))
            .save_file()
        else {
            return;
        };
        let path = if path.extension().is_none() {
            path.with_extension(ext)
        } else {
            path
        };
        self.remember_folder(&path, true);
        self.status = match sumi_format::save_psd(self.doc.editor.document(), &path, big) {
            Ok(notes) => {
                self.ui_cfg.add_recent(&path);
                if notes.is_empty() {
                    trf("已导出 {path}", &[("path", &path.display())])
                } else {
                    trf(
                        "已导出 {path}（{notes}）",
                        &[
                            ("path", &path.display()),
                            ("notes", &crate::i18n::notices(&notes).join(tr("；"))),
                        ],
                    )
                }
            }
            Err(e) => trf(
                "⚠ 导出失败：{error}",
                &[("error", &crate::i18n::error_text(&e))],
            ),
        };
    }

    /// 导出 → .sai2: write a copy without changing the open file.
    pub fn export_sai2(&mut self) {
        let Some(path) = self
            .file_dialog(true)
            .add_filter("SAI 2", &["sai2"])
            .set_file_name(format!("{}.sai2", self.doc_name()))
            .save_file()
        else {
            return;
        };
        let path = if path.extension().is_none() {
            path.with_extension("sai2")
        } else {
            path
        };
        self.remember_folder(&path, true);
        self.status = match sumi_format::save(self.doc.editor.document(), &path) {
            Ok(()) => {
                self.ui_cfg.add_recent(&path);
                trf("已导出 {path}", &[("path", &path.display())])
            }
            Err(e) => trf(
                "⚠ 导出失败：{error}",
                &[("error", &crate::i18n::error_text(&e))],
            ),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_steps_are_sorted() {
        assert!(ZOOM_STEPS.windows(2).all(|w| w[0] < w[1]));
        assert!(ZOOM_STEPS.contains(&1.0));
    }
}

#[cfg(test)]
mod hidden_view_tests {
    use super::*;

    #[test]
    fn hidden_view_blocks_edits_and_allows_document_navigation() {
        for edit in [
            Act::Undo,
            Act::MergeDown,
            Act::Fill,
            Act::Paste,
            Act::InvertSelection,
        ] {
            assert!(edit.edits_document());
        }
        for navigation in [Act::Open, Act::New, Act::SwitchDoc(1), Act::NewDockedView] {
            assert!(!navigation.edits_document());
        }
    }
}
