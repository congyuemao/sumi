//! Menu and shortcut execution. Admission happens once on the original
//! action. Family handlers receive only variants they can execute.

use std::f32::consts::PI;

use eframe::egui;
use sumi_core::Command;

use super::{Act, GroupStep, Show, ToolPick, ZOOM_STEPS};
use crate::app::settings::file_viewer::Destination;
use crate::app::{App, CanvasSizeDialog, GrowDialog, ImageSizeDialog, Pending};
use crate::i18n::{tr, trf};

// Keep the public Act flat for menus, shortcut tables and admission rules.
// This one list generates private subsets and the exhaustive conversion.
// To find what an action does, look up its name here: the family it stands
// under names the handler (`EditAction` -> `run_edit_action` and so on). The
// families follow the menus; what is in no menu stands with what it changes.
// Adding an Act breaks the conversion until it is listed here, then the
// corresponding handler must match it. Payloads move straight through.
macro_rules! action_families {
    ($(
        $family:ident($action:ident) {
            $($variant:ident $(($($arg:ident: $ty:ty),+))?),* $(,)?
        }
    )+) => {
        enum Family { $($family($action)),+ }
        $(
            enum $action { $($variant $(($($ty),+))?),* }
        )+

        impl From<Act> for Family {
            fn from(act: Act) -> Self {
                match act {
                    $($(
                        Act::$variant $(($($arg),+))? =>
                            Self::$family($action::$variant $(($($arg),+))?),
                    )*)+
                }
            }
        }
    };
}

action_families! {
    File(FileAction) {
        CloseFile,
        CloseDoc,
        CloseAllViews,
        New,
        ToggleFileViewer,
        Open,
        OpenInViewer,
        FromClipboard,
        Recent(index: usize),
        ClearRecent,
        Save,
        SaveAs,
        SaveInViewer,
        ExportSai2,
        ExportBitmap(format: sumi_format::BitmapFormat),
        ExportJpeg,
        ExportPng,
        ExportPsd(big: bool),
        Recover,
        Exit,
    }
    Edit(EditAction) {
        Undo,
        UndoBatch,
        RedoBatch,
        Redo,
        Cut,
        Copy,
        Paste,
        PasteKeep,
        ImageSize,
        CanvasSize,
        TrimCanvas,
        EditCanvasColor,
        CanvasBackground(mode: u8),
        FlipCanvas(horizontal: bool),
        RotateCanvas(clockwise: bool),
        BrushDensity(percent: u32),
        BrushSize(bigger: bool),
        ToolGroup(step: GroupStep),
        Tool(pick: ToolPick),
        SwapColors,
        ToggleTransparent,
        LineMode,
    }
    Layer(LayerAction) {
        NewLayer,
        NewFolder,
        NewPenLayer,
        NewPerspectiveRuler(points: u32),
        NewGrid(points: u32),
        GridSnap(mode: u8),
        GridShift(axis: super::Axis, far: bool),
        Rasterize,
        DuplicateLayer,
        DeleteLayer,
        ClearLayer,
        TransferDown,
        MergeDown,
        MergeVisible,
        Flatten,
        Fill,
        LuminanceToOpacity,
        EffectColor(color: sumi_core::EffectColor),
        ToggleRuler,
        RulerKind(kind: super::RulerKind),
        IgnoreRuler,
        LockPivot,
        AlignPivot(axis: super::Axis),
        FitGridPlane(plane: sumi_core::persgrid::RulerPlane),
        ResetPerspective,
        ResetRuler,
        NewSymmetryRuler,
        IgnoreSymmetry,
        MaterializeSymmetry,
        FreeTransform,
        FlipLayer(horizontal: bool),
        RotateLayer(clockwise: bool),
        LayerProps,
        ToggleVisibility,
        ShowAlone,
        MarkVisibility,
        ToggleMarkedVisibility,
        ShowMarkedAlone,
        RaiseLayer(up: bool),
        LayerToEnd(top: bool),
        StepActive(up: bool),
        Nudge(dx: i8, dy: i8),
    }
    Selection(SelectionAction) {
        SelectAll,
        SelectPen(strokes: bool),
        ClearPenSelection,
        Deselect,
        InvertSelection,
        ShowSelectionEdge,
        GrowDialog(grow: bool),
        FeatherDialog,
        GrowOne(grow: bool),
    }
    View(ViewAction) {
        SwitchDoc(index: usize),
        NewDockedView,
        NewView,
        OpenReferenceImage,
        ZoomIn,
        ZoomOut,
        RotateView(clockwise: bool),
        MirrorView,
        Zoom100,
        Fit,
        ResetPosition,
        ResetAngle,
        ZoomAtCursor(zoom_in: bool),
        ScrollView(dx: i8, dy: i8),
        StepView(next: bool),
    }
    Filter(FilterAction) {
        Filter(kind: super::FilterKind),
    }
    Window(WindowAction) {
        Mcp,
        None,
        AssetFolder,
        AssetManager,
        About,
        CreateAsset(kind: sumi_core::texture::Kind),
        KeysDialog,
        ImportSaiTools,
        Show(panel: Show),
        Scale(scale: super::UiScale),
        SizeCircle,
        CursorInfo,
        DotCursor,
        SizeNumbersOnly,
        SizeListOnTop,
        AllPanels,
        FullScreen,
        NavLayerRight,
        ColorToolRight,
        Detach(index: usize),
        Settings,
        HsvMode(mode: super::HsvMode),
        SwatchSize(size: super::SwatchSize),
    }
}

fn toggle_panel(c: &mut crate::ui::config::UiConfig, panel: Show) {
    let flag = match panel {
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
        // Hidden edits leave text alone. Every other action commits it
        // before checking the MCP and gesture gates, even on refusal.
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
        match Family::from(act) {
            Family::File(action) => self.run_file_action(action, ctx),
            Family::Edit(action) => self.run_edit_action(action),
            Family::Layer(action) => self.run_layer_action(action, ctx),
            Family::Selection(action) => self.run_selection_action(action),
            Family::View(action) => self.run_view_action(action, ctx),
            Family::Filter(action) => self.run_filter_action(action),
            Family::Window(action) => self.run_window_action(action, ctx),
        }
    }

    fn run_file_action(&mut self, act: FileAction, ctx: &egui::Context) {
        match act {
            FileAction::CloseFile => self.request_close_file(),
            FileAction::CloseDoc => self.request_close_doc(self.active),
            FileAction::CloseAllViews => self.request_close_all_views(),
            FileAction::New => self.request(Pending::NewDocument),
            FileAction::ToggleFileViewer => {
                self.ui_cfg.use_file_viewer = !self.ui_cfg.use_file_viewer
            }
            FileAction::Open | FileAction::OpenInViewer => {
                if self.ui_cfg.use_file_viewer || matches!(act, FileAction::OpenInViewer) {
                    self.show_file_viewer(ctx, Destination::Open, None);
                } else {
                    self.request(Pending::Open);
                }
            }
            FileAction::FromClipboard => self.request(Pending::NewFromClipboard),
            FileAction::Recent(i) => {
                if let Some(p) = self.ui_cfg.recent.get(i).cloned() {
                    if p.is_file() {
                        self.request(Pending::OpenPath(p));
                    } else {
                        self.ui_cfg.recent.remove(i);
                        self.status = trf("⚠ 文件不存在：{path}", &[("path", &p.display())]);
                    }
                }
            }
            FileAction::ClearRecent => self.ui_cfg.recent.clear(),
            FileAction::Save => self.choose_save_path(ctx, &Act::Save, None),
            FileAction::SaveAs => self.choose_save_path(ctx, &Act::SaveAs, None),
            FileAction::SaveInViewer => self.choose_save_path(ctx, &Act::SaveInViewer, None),
            FileAction::ExportSai2 => self.export_sai2(),
            FileAction::ExportBitmap(format) => {
                self.bitmap_export =
                    Some((format, self.doc.editor.document().background.is_none()));
            }
            FileAction::ExportJpeg => {
                self.jpeg_export = Some((90, sumi_format::Subsampling::default()))
            }
            FileAction::ExportPng => self.export_png(),
            FileAction::ExportPsd(big) => self.export_psd(big),
            FileAction::Recover => self.open_recover_dialog(),
            FileAction::Exit => self.request(Pending::Close),
        }
    }

    fn run_edit_action(&mut self, act: EditAction) {
        match act {
            EditAction::Undo => self.undo(),
            EditAction::UndoBatch => self.history_batch(false),
            EditAction::RedoBatch => self.history_batch(true),
            EditAction::Redo => self.redo(),
            EditAction::Cut => self.cut(),
            EditAction::Copy => {
                self.copy();
            }
            EditAction::Paste => self.paste(false),
            EditAction::PasteKeep => self.paste(true),
            EditAction::ImageSize => {
                self.doc.image_dlg = Some(ImageSizeDialog::for_doc(self.doc.editor.document()))
            }
            EditAction::CanvasSize => {
                self.doc.canvas_dlg = Some(CanvasSizeDialog::for_doc(self.doc.editor.document()))
            }
            EditAction::TrimCanvas => {
                self.apply(Command::TrimCanvas);
            }
            EditAction::EditCanvasColor => self.edit_canvas_color(),
            EditAction::CanvasBackground(mode) => {
                let mut background = self.doc.editor.document().canvas_background();
                if background.mode != mode {
                    background.mode = mode;
                    self.apply(Command::SetCanvasBackground { background });
                }
            }
            EditAction::FlipCanvas(horizontal) => {
                self.apply(Command::FlipCanvas { horizontal });
            }
            EditAction::RotateCanvas(clockwise) => {
                self.apply(Command::RotateCanvas90 { clockwise });
            }
            EditAction::BrushDensity(percent) => {
                self.brush_mut().density = (percent as f32 / 100.0).clamp(0.01, 1.0);
            }
            EditAction::BrushSize(bigger) => {
                let limit = self.brush_size_limit();
                let b = self.brush_mut();
                let f = if bigger { 1.15 } else { 1.0 / 1.15 };
                b.size = (b.size * f).clamp(0.5, limit);
            }
            EditAction::ToolGroup(step) => self.step_tool_group(step),
            EditAction::Tool(pick) => match pick {
                ToolPick::Brush(kind) => self.set_brush_tool(kind),
                ToolPick::Canvas(tool) => self.set_canvas_tool(tool),
                ToolPick::SelectionPen(eraser) => self.select_selection_pen(eraser),
                ToolPick::Custom(uid) => {
                    if let Some(i) = self.custom_index(uid) {
                        self.select_custom(i);
                    }
                }
            },
            EditAction::SwapColors => self.swap_colors(),
            EditAction::ToggleTransparent => self.toggle_transparent(),
            EditAction::LineMode => self.toggle_shortcut_line_mode(),
        }
    }

    fn run_layer_action(&mut self, act: LayerAction, ctx: &egui::Context) {
        match act {
            LayerAction::NewLayer => self.new_layer(),
            LayerAction::NewFolder => self.new_folder(),
            LayerAction::NewPenLayer => self.new_pen_layer(),
            LayerAction::NewPerspectiveRuler(points) => self.new_perspective_ruler(points),
            LayerAction::NewGrid(points) => self.new_grid_layer(points),
            LayerAction::GridSnap(mode) => self.set_grid_snap(mode),
            LayerAction::GridShift(axis, far) => self.shift_grid(axis, far),
            LayerAction::Rasterize => {
                self.apply(Command::RasterizeLayer {
                    layer: self.doc.active_layer,
                });
            }
            LayerAction::DuplicateLayer => self.duplicate_layer(),
            LayerAction::DeleteLayer => {
                self.apply(Command::DeleteLayer {
                    layer: self.doc.active_layer,
                });
            }
            LayerAction::ClearLayer => self.clear_layer(),
            LayerAction::TransferDown => self.merge_down(true),
            LayerAction::MergeDown => self.merge_down(false),
            LayerAction::MergeVisible => self.merge_all(false),
            LayerAction::Flatten => self.merge_all(true),
            LayerAction::Fill => self.fill_layer(),
            LayerAction::LuminanceToOpacity => {
                self.apply(Command::LuminanceToOpacity {
                    layer: self.doc.active_layer,
                });
            }
            LayerAction::EffectColor(color) => {
                self.apply(Command::SetEffectColor { color });
            }
            LayerAction::ToggleRuler => self.toggle_ruler(),
            LayerAction::RulerKind(k) => self.set_ruler_kind(k),
            LayerAction::IgnoreRuler => self.toggle_shortcut_ignore_ruler(),
            LayerAction::LockPivot => self.doc.ruler.lock_pivot = !self.doc.ruler.lock_pivot,
            LayerAction::AlignPivot(axis) => {
                if let Some((pivot, angle)) = self.ruler_alignment(axis) {
                    self.doc.ruler.pivot = pivot;
                    self.doc.ruler.angle = angle;
                    self.doc.ruler.lock_pivot = true;
                }
            }
            LayerAction::FitGridPlane(plane) => self.fit_grid_plane(plane),
            LayerAction::ResetPerspective => self.reset_perspective_ruler(),
            LayerAction::ResetRuler => self.reset_ruler(),
            LayerAction::NewSymmetryRuler => self.new_symmetry_ruler(),
            LayerAction::IgnoreSymmetry => self.ignore_symmetry = !self.ignore_symmetry,
            LayerAction::MaterializeSymmetry => self.materialize_symmetry(),
            LayerAction::FreeTransform => self.toggle_transform(),
            // Rulers use document commands directly. Keep both guards before
            // the ordinary layer operations (which may start a transform).
            LayerAction::FlipLayer(horizontal)
                if self.selected_perspective_ruler().is_some()
                    || self.selected_symmetry_ruler().is_some() =>
            {
                self.apply(Command::FlipLayer {
                    layer: self.doc.active_layer,
                    horizontal,
                });
            }
            LayerAction::RotateLayer(clockwise)
                if self.selected_perspective_ruler().is_some()
                    || self.selected_symmetry_ruler().is_some() =>
            {
                self.apply(Command::RotateLayer90 {
                    layer: self.doc.active_layer,
                    clockwise,
                });
            }
            LayerAction::FlipLayer(horizontal) => self.flip_layer(horizontal),
            LayerAction::RotateLayer(clockwise) => self.rotate_layer(clockwise),
            LayerAction::LayerProps => {
                self.open_layer_props(self.doc.active_layer);
            }
            LayerAction::ToggleVisibility => self.toggle_layer_visibility(self.doc.active_layer),
            LayerAction::ShowAlone => self.show_layer_alone(self.doc.active_layer),
            LayerAction::MarkVisibility => self.mark_visibility(self.doc.active_layer),
            LayerAction::ToggleMarkedVisibility => {
                if let Some(id) = self.marked_visibility_folder() {
                    self.toggle_layer_visibility(id);
                }
            }
            LayerAction::ShowMarkedAlone => {
                if let Some(id) = self.marked_visibility_folder() {
                    self.show_layer_alone(id);
                }
            }
            LayerAction::RaiseLayer(up) => crate::layers::raise_layer(self, up),
            LayerAction::LayerToEnd(top) => self.layer_to_end(top),
            LayerAction::StepActive(up) => self.step_active(up),
            LayerAction::Nudge(dx, dy) => {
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

    fn run_selection_action(&mut self, act: SelectionAction) {
        match act {
            SelectionAction::SelectAll => self.select_all(),
            SelectionAction::SelectPen(strokes) => self.select_pen_by_mask(strokes),
            SelectionAction::ClearPenSelection => self.clear_pen_selection(),
            SelectionAction::Deselect => self.deselect(),
            SelectionAction::InvertSelection => self.invert_selection(),
            SelectionAction::ShowSelectionEdge => self.show_selection = !self.show_selection,
            SelectionAction::GrowDialog(grow) => self.doc.grow_dlg = Some(GrowDialog::new(grow)),
            SelectionAction::FeatherDialog => self.doc.grow_dlg = Some(GrowDialog::feather()),
            SelectionAction::GrowOne(grow) => self.grow_selection(1, grow),
        }
    }

    fn run_view_action(&mut self, act: ViewAction, ctx: &egui::Context) {
        let area = self.canvas_area;
        let step = PI / 12.0;
        match act {
            ViewAction::SwitchDoc(index) => self.switch_doc(index),
            ViewAction::NewDockedView => self.new_view(),
            ViewAction::NewView => self.new_reference_view(),
            ViewAction::OpenReferenceImage => self.choose_reference_images(),
            ViewAction::ZoomIn => self.zoom_step(true),
            ViewAction::ZoomOut => self.zoom_step(false),
            ViewAction::RotateView(cw) => {
                self.view
                    .rotate_at(area, area.center(), if cw { step } else { -step });
                self.auto_fit = false;
            }
            ViewAction::MirrorView => self.view.toggle_mirror(area),
            ViewAction::Zoom100 => self.zoom_to(1.0),
            ViewAction::Fit => self.request_fit(),
            ViewAction::ResetPosition => self.reset_view_position(),
            ViewAction::ResetAngle => {
                self.view.set_angle(area, 0.0);
            }
            ViewAction::ZoomAtCursor(zoom_in) => {
                let at = ctx
                    .pointer_hover_pos()
                    .filter(|p| area.contains(*p))
                    .unwrap_or(area.center());
                self.view
                    .zoom_at(area, at, if zoom_in { 1.25 } else { 0.8 });
                self.auto_fit = false;
            }
            ViewAction::ScrollView(dx, dy) => {
                self.view.offset += egui::vec2(f32::from(dx), f32::from(dy)) * 40.0;
                self.auto_fit = false;
            }
            ViewAction::StepView(next) => {
                self.cancel_shortcut_holds();
                let count = self.doc_count();
                self.switch_doc((self.active + if next { 1 } else { count - 1 }) % count);
            }
        }
    }

    fn run_filter_action(&mut self, act: FilterAction) {
        match act {
            FilterAction::Filter(k) => self.open_filter(k),
        }
    }

    fn run_window_action(&mut self, act: WindowAction, ctx: &egui::Context) {
        match act {
            WindowAction::Mcp => self.set_mcp_enabled(!self.ui_cfg.mcp_enabled, ctx),
            WindowAction::None => {}
            WindowAction::AssetFolder => self.choose_asset_folder(),
            WindowAction::AssetManager => self.open_asset_manager(),
            WindowAction::About => self.open_about(),
            WindowAction::CreateAsset(kind) => self.open_asset_creation(kind),
            WindowAction::KeysDialog => self.open_keys_dialog(),
            WindowAction::ImportSaiTools => self.import_sai_tools(),
            WindowAction::Show(panel) => toggle_panel(&mut self.ui_cfg, panel),
            WindowAction::Scale(s) => self.ui_cfg.scale = s,
            WindowAction::SizeCircle => self.ui_cfg.size_circle = !self.ui_cfg.size_circle,
            WindowAction::CursorInfo => self.show_cursor_info = !self.show_cursor_info,
            WindowAction::DotCursor => self.ui_cfg.dot_cursor = !self.ui_cfg.dot_cursor,
            WindowAction::SizeNumbersOnly => {
                self.ui_cfg.size_numbers_only = !self.ui_cfg.size_numbers_only
            }
            WindowAction::SizeListOnTop => {
                self.ui_cfg.size_list_on_top = !self.ui_cfg.size_list_on_top
            }
            WindowAction::AllPanels => self.ui_cfg.show_all_panels = !self.ui_cfg.show_all_panels,
            WindowAction::FullScreen => self.toggle_fullscreen(ctx),
            WindowAction::NavLayerRight => {
                self.ui_cfg.nav_layer_right = !self.ui_cfg.nav_layer_right
            }
            WindowAction::ColorToolRight => {
                self.ui_cfg.color_tool_right = !self.ui_cfg.color_tool_right
            }
            WindowAction::Detach(i) => self.ui_cfg.detached[i] = !self.ui_cfg.detached[i],
            WindowAction::Settings => self.open_settings(),
            WindowAction::HsvMode(m) => self.ui_cfg.hsv_mode = m,
            WindowAction::SwatchSize(s) => self.ui_cfg.set_swatch_size(s),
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
        self.finish_document_edits();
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
        if !self.export_name_fits(&path, &[ext]) {
            return;
        }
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
        self.finish_document_edits();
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
        if !self.export_name_fits(&path, &["sai2"]) {
            return;
        }
        self.remember_folder(&path, true);
        self.status = match sumi_format::save(self.doc.editor.document(), &path) {
            Ok(()) => {
                self.claim_file(&path);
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
    fn routing_preserves_payload_order_and_distinct_commands() {
        assert!(matches!(
            Family::from(Act::Nudge(-1, 2)),
            Family::Layer(LayerAction::Nudge(-1, 2))
        ));
        assert!(matches!(
            Family::from(Act::ScrollView(3, -4)),
            Family::View(ViewAction::ScrollView(3, -4))
        ));
        assert!(matches!(
            Family::from(Act::SaveInViewer),
            Family::File(FileAction::SaveInViewer)
        ));
        assert!(matches!(
            Family::from(Act::SaveAs),
            Family::File(FileAction::SaveAs)
        ));
        assert!(matches!(
            Family::from(Act::GrowDialog(false)),
            Family::Selection(SelectionAction::GrowDialog(false))
        ));
        assert!(matches!(
            Family::from(Act::BrushDensity(25)),
            Family::Edit(EditAction::BrushDensity(25))
        ));
        assert!(matches!(
            Family::from(Act::Show(Show::Rgb)),
            Family::Window(WindowAction::Show(Show::Rgb))
        ));
    }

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
