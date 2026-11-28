//! Application state, frame loop and canvas input.

mod canvas_input;
mod canvas_view;
pub(crate) use canvas_view::FrameLog;
mod docs;
mod documents;
mod editing;
mod frame;
mod keyboard;
mod labels;
mod selection;
mod strokes;
mod tools;
mod transforms;

pub(crate) mod about;
mod asset_manager;
pub(crate) mod assets;
mod brush_preferences;
mod chrome;
mod color_panel;
mod dialogs;
mod extra;
pub mod filters;
mod floating;
mod gradient;
mod keys_dialog;
pub mod layout;
mod mcp;
mod menus;
mod migrate;
mod migrate_import;
mod migrate_v1;
pub(crate) use menus::Act;
mod navigator;
pub mod pen;
pub(crate) mod persgrid;
pub(crate) mod persruler;
mod recovery;
pub(crate) mod reference_images;
mod reference_views;
mod restored;
pub(crate) mod rulers;
mod sai_tools;
pub(crate) mod scratchpad;
mod settings;
mod shape;
mod shortcut_state;
mod shortcuts;
pub(crate) mod symmruler;
mod text;
mod tool_options;
mod tool_panel;
pub(crate) mod tools_store;

pub use documents::top_raster;
pub use extra::Pending;
use labels::zh_label;
pub use labels::{mode_name, tool_name};
use sumi_format::history::{Entry, Session};
pub use tools::{default_sel_brushes, tool_key};

use std::collections::HashSet;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, Key, KeyboardShortcut, Modifiers, Pos2, Rect, Sense, Stroke, Vec2,
};
use sumi_core::gridwarp::GridKind;
use sumi_core::resample::Mode;
use sumi_core::selection::Combine;
use sumi_core::tile::TileKey;
use sumi_core::{
    Anchor, BrushParams, Color, Command, Dirty, Document, Editor, Layer, LayerId, Outcome,
    SampleSource, StrokeBuilder, StrokePoint, Target, ToolKind, io, transform,
};

use crate::canvas::{TileTextures, View};
use crate::i18n::tr;
use crate::panels;
use crate::selecting::{Ants, SelDrag, SelShape, WandSettings};
use crate::selftest::SelfTest;
use crate::ui::config::UiConfig;
use crate::ui::icons::Icons;
use crate::ui::menu::MenuState;
use crate::ui::sysinfo::UsageCache;
use crate::ui::theme::Metrics;
use crate::xform::{MoveDrag, Transform, XformKind, compute_preview};
use sumi_core::ruler::Ruler;
use sumi_core::stabilizer::{Level, StrokeInput};
use sumi_core::symmetry::Symmetry;

/// Screen radius (points) within which a transform handle is grabbed.
const HANDLE_RADIUS: f32 = 8.0;

/// A stroke that is being drawn right now.
struct ActiveStroke {
    layer: LayerId,
    builder: StrokeBuilder,
    stabilizer: StrokeInput,
    target: Target,
    /// The symmetry ruler in effect when the stroke began.
    symmetry: Option<Symmetry>,
    /// Last raw pen sample (before smoothing), to drop exact repeats.
    last_raw: Option<StrokePoint>,
    /// Smoothed points actually drawn; they become the stroke command.
    points: Vec<StrokePoint>,
    /// A 钢笔 stroke on a pen layer: it becomes a vector line.
    pen: bool,
    /// A straight drag replaces its preview instead of accumulating samples.
    straight: bool,
}

impl ActiveStroke {
    /// Add one smoothed point to the stroke. `layer` is the layer being
    /// painted (unchanged while the stroke is drawn).
    fn add(&mut self, layer: &Layer, p: StrokePoint) -> bool {
        if self.points.last() == Some(&p) || self.builder.push(layer, p).is_err() {
            return false;
        }
        self.points.push(p);
        true
    }
}

/// The non-brush tools of SAI's tool panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasTool {
    Move,
    Zoom,
    Rotate,
    Hand,
    Rect,
    Lasso,
    Wand,
    Bucket,
    Gradient,
    Shape,
    Text,
    Picker,
}

impl CanvasTool {
    pub const ALL: [CanvasTool; 12] = [
        CanvasTool::Move,
        CanvasTool::Zoom,
        CanvasTool::Rotate,
        CanvasTool::Hand,
        CanvasTool::Rect,
        CanvasTool::Lasso,
        CanvasTool::Wand,
        CanvasTool::Bucket,
        CanvasTool::Gradient,
        CanvasTool::Shape,
        CanvasTool::Text,
        CanvasTool::Picker,
    ];

    pub fn name(self) -> &'static str {
        tr(self.name_key())
    }

    // The MCP tool inventory also uses these names in the source language.
    fn name_key(self) -> &'static str {
        match self {
            CanvasTool::Move => "移动",       // i18n: key
            CanvasTool::Zoom => "放大视图",   // i18n: key
            CanvasTool::Rotate => "旋转视图", // i18n: key
            CanvasTool::Hand => "抓手",       // i18n: key
            CanvasTool::Rect => "选择框",     // i18n: key
            CanvasTool::Lasso => "套索",      // i18n: key
            CanvasTool::Wand => "魔棒",       // i18n: key
            CanvasTool::Bucket => "油漆桶",   // i18n: key
            CanvasTool::Gradient => "渐变",   // i18n: key
            CanvasTool::Shape => "形状",      // i18n: key
            CanvasTool::Text => "文字",       // i18n: key
            CanvasTool::Picker => "吸管",     // i18n: key
        }
    }

    /// Single-key shortcut (SAI 2 has none for the move tool; Ctrl+drag
    /// moves with any tool).
    pub fn key(self) -> Option<Key> {
        match self {
            CanvasTool::Move
            | CanvasTool::Zoom
            | CanvasTool::Rotate
            | CanvasTool::Hand
            | CanvasTool::Text => None,
            CanvasTool::Rect => Some(Key::M),
            CanvasTool::Lasso => Some(Key::L),
            CanvasTool::Wand => Some(Key::W),
            CanvasTool::Bucket | CanvasTool::Gradient | CanvasTool::Picker | CanvasTool::Shape => {
                None
            }
        }
    }
}

/// Settings of the "new canvas" dialog.
pub struct NewDocDialog {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub transparent: bool,
    /// Print resolution in dots per inch, and the units shown (indices
    /// into the dialog's unit lists).
    pub dpi: f64,
    pub unit: usize,
    pub dpi_unit: usize,
    preset: Option<usize>,
    preset_editor: Option<CanvasPresetEditor>,
}

struct CanvasPresetEditor {
    index: Option<usize>,
    draft: crate::ui::config::CanvasPreset,
    delete: bool,
}

/// 扩大/收缩选区 dialog.
pub struct GrowDialog {
    pub pixels: u32,
    pub grow: bool,
    /// sumi's 羽化选区 uses the same dialog: `pixels` is the radius.
    pub feather: bool,
}

/// Size-entry units may also be percent; only document display units are saved.
pub struct PrintFields {
    dpi: f64,
    input_unit: usize,
    input_density: usize,
    display_unit: usize,
    display_density: usize,
}

/// 画布尺寸 dialog (no scaling).
pub struct CanvasSizeDialog {
    pub width: u32,
    pub height: u32,
    pub anchor: Anchor,
    extension: bool,
    edges: [i32; 4],
    edge_text: [String; 4],
    edge_unit: usize,
    print: PrintFields,
}

/// 图像尺寸 dialog (the picture is scaled).
pub struct ImageSizeDialog {
    pub width: u32,
    pub height: u32,
    pub keep_ratio: bool,
    pub mode: Mode,
    print: PrintFields,
    lock_pixels: bool,
    // Physical size at the start of DPI editing, before pixel rounding.
    dpi_base: (u32, u32, f64),
}

pub struct App {
    /// Inactive documents; the active slot is parked on App.
    docs: Vec<Option<docs::DocParts>>,
    /// The view selector: each view shows one document (several views may
    /// show the same one).
    tabs: docs::Tabs,
    /// The active view, an index into `tabs`.
    pub(crate) active: usize,
    quit_next: Option<usize>,
    pub(crate) tab_first: usize,
    /// The view selector's right-click menu.
    view_tab_menu: crate::ui::menu::MenuState,
    /// A view tab being dragged to another place: (view, where the press
    /// started).
    view_tab_drag: Option<(usize, egui::Pos2)>,
    /// A layer dragged out of the layer panel and released at this point,
    /// in this frame (the view selector copies it to the view it lands on;
    /// the panels draw in either order, so the frame number says whether
    /// the drop is still fresh).
    pub(crate) layer_dropped: Option<(LayerId, egui::Pos2, u64)>,
    /// By default a single view fills the view area, as in SAI 2. Restoring
    /// the views shows them as windows inside that area.
    pub(crate) views_maximized: bool,
    /// A restored view window being moved or resized.
    view_window_drag: Option<restored::WindowDrag>,
    /// The other restored windows showing the active canvas: their tiles
    /// are kept with the active view's (one `ensure` for all of them).
    pub(crate) extra_regions: Vec<crate::canvas::ViewRegion>,
    pub editor: Editor,
    mcp_tools: sumi_mcp::SumiServer,
    mcp: Option<sumi_mcp::attach::Host>,
    mcp_job: Option<mcp::Job>,
    /// History batches each connected AI client made, as (editor instance, batch).
    mcp_clients: std::collections::HashMap<u64, std::collections::HashSet<(u64, u64)>>,
    mcp_last: Option<mcp::LastAction>,
    pub(crate) mcp_paused: bool,
    pub(crate) mcp_snapshots: usize,
    pub view: View,
    needs_fit: bool,
    /// Re-fit when the canvas area is resized, until the user zooms or pans.
    auto_fit: bool,
    last_area_size: egui::Vec2,
    last_doc_size: (u32, u32),
    pending_zoom: Option<f32>,
    tiles: TileTextures,
    pub(crate) gpu_display: crate::gpu_display::GpuDisplay,
    /// Per-frame canvas timings, recorded only while a timing session runs.
    pub(crate) frame_log: Option<FrameLog>,
    /// Tiles a finished preview left on screen; redrawn next frame.
    stale_tiles: HashSet<TileKey>,
    /// The SAI brush tool in use (when `canvas_tool` is `None`).
    pub tool: ToolKind,
    /// A move or selection tool, used instead of the brush tool.
    pub canvas_tool: Option<CanvasTool>,
    /// Settings of every tool, in `ToolKind::ALL` order.
    brushes: Vec<BrushParams>,
    /// The current (foreground) color, shared by all tools (as in SAI).
    pub color: Color,
    /// The background color (X swaps them).
    pub bg_color: Color,
    /// Paint with the transparent color: every brush erases (SAI's "-").
    pub transparent_paint: bool,
    /// The bucket's area settings (like the magic wand's).
    pub bucket: WandSettings,
    /// The color picker reads the picture as shown (true, SAI's 拼合图像)
    /// or only the current layer.
    pub pick_merged: bool,
    /// Picking while the button is held (drag to keep picking).
    picking: bool,
    /// `Editor::state_id` when the document was last saved or opened.
    saved_state: u64,
    /// An action waiting for the "save changes?" answer.
    pub unsaved: Option<Pending>,
    /// Files picked together that wait for an earlier "reopen?" answer.
    pub(crate) open_queue: std::collections::VecDeque<std::path::PathBuf>,
    /// Closing was confirmed (or nothing was unsaved).
    allow_close: bool,
    send_close: bool,
    /// What sumi itself last copied.
    clip: Option<extra::Clip>,
    /// Where recovery sessions are kept.
    pub(crate) history_root: std::path::PathBuf,
    /// The journal of the current document (crash recovery, disk history).
    session: Option<Session>,
    session_record: bool,
    /// The 恢复文件 window.
    pub recover: Option<recovery::RecoverDialog>,
    /// Stroke smoothing, as in SAI's "Stabilizer" list.
    pub stabilizer: Level,
    /// The 尺子 menu's ruler (not saved with the document, as in SAI).
    pub ruler: Ruler,
    /// SAI Brush_IgnoreSymmt is shared by every document in this window.
    pub ignore_symmetry: bool,
    symm_sequence: u64,
    /// A Ctrl+drag holding a ruler or the symmetry.
    guide_drag: Option<rulers::GuideDrag>,
    grids: persgrid::GridState,
    pers_rulers: persruler::RulerState,
    pub active_layer: LayerId,
    /// Paint on the active layer's mask instead of its pixels (SAI: the
    /// mask thumbnail is clicked).
    pub edit_mask: bool,
    /// Folders shown closed in the layer panel.
    pub collapsed: HashSet<LayerId>,
    pub visibility: crate::layers::visibility::Visibility,
    /// Layers picked with Shift+click besides the active one (for 组合).
    pub multi: HashSet<LayerId>,
    /// A layer being dragged in the layer panel.
    pub layer_drag: Option<LayerId>,
    stroke: Option<ActiveStroke>,
    pub sel_drag: Option<SelDrag>,
    pub selection_ellipse: bool,
    pub move_drag: Option<MoveDrag>,
    move_threshold: f32,
    move_started: bool,
    pub tool_gestures: tools_store::ToolGestures,
    zoom_drag: Option<canvas_input::ZoomGesture>,
    pub transform: Option<Transform>,
    /// Resampling used when a transform is applied (the live preview while
    /// dragging is bilinear).
    pub resample: Mode,
    /// Columns and rows of a new 网格变形 grid, and its kind.
    pub grid_size: (usize, usize),
    pub grid_kind: GridKind,
    /// 透视 of free deform, 0..=100 (SAI's slider).
    pub perspective: f32,
    pub wand: WandSettings,
    pub ants: Ants,
    /// Ctrl+H: show the selection outline.
    pub show_selection: bool,
    pub(crate) tablet: crate::tablet::Tablet,
    /// Latest pressure from the active backend (None = mouse, use 1.0).
    pen_force: Option<f32>,
    pen_packet: Option<crate::tablet::PenPacket>,
    ver1_input: strokes::Ver1Stream,
    /// Only the viewport that began a gesture may feed it pointer samples.
    canvas_gesture: Option<egui::ViewportId>,
    collapse_unassigned: bool,
    pub(crate) show_cursor_info: bool,
    cursor_canvas: Option<Pos2>,
    pub status: String,
    pub new_doc: Option<NewDocDialog>,
    pub settings: Option<settings::SettingsDialog>,
    pub filter: Option<filters::FilterDialog>,
    pub(crate) bitmap_export: Option<(sumi_format::BitmapFormat, bool)>,
    filter_worker: Option<std::thread::JoinHandle<()>>,
    pub(crate) jpeg_export: Option<(u8, sumi_format::Subsampling)>,
    pub blur_sample_outside: bool,
    pub blur_radius: f32,
    pub blur_scale: usize,
    pub gradient: gradient::GradientSettings,
    /// 选区笔 (`Some(false)`) or 选区擦 (`Some(true)`) in use: strokes paint
    /// the selection.
    pub sel_pen: Option<bool>,
    /// Settings of the selection pen and eraser.
    pub sel_brushes: [BrushParams; 2],
    pub grad: Option<gradient::GradDrag>,
    pub shape_kind: sumi_core::linework::FigureKind,
    pub shape_drag: Option<shape::ShapeDrag>,
    shape_seq: u64,
    pub text_defaults: text::TextOptions,
    pub text_edit: Option<text::TextEdit>,
    /// Inline copy/cut output captured without touching the system clipboard.
    pub(crate) text_clip_probe: Option<String>,
    /// Filled the first time the text tool's options are shown: the font
    /// index is built on a background thread from start-up on.
    text_fonts: Vec<crate::ui::widgets::DropItem>,
    text_drag: Option<text::TextDrag>,
    text_seq: u64,
    pub grow_dlg: Option<GrowDialog>,
    pub canvas_dlg: Option<CanvasSizeDialog>,
    pub image_dlg: Option<ImageSizeDialog>,
    /// Text being edited in the layer-name field.
    pub rename_buf: Option<(LayerId, String)>,
    /// Where the canvas was drawn last frame (screen points).
    pub canvas_area: Rect,
    pub selftest: Option<SelfTest>,
    /// The .sai2 file the document was opened from or last saved to.
    imported_from: Option<std::path::PathBuf>,
    pub file: Option<std::path::PathBuf>,
    /// Notes from the last open (approximated or skipped parts), shown in a window.
    /// Kept as notices so they follow a language change while shown.
    pub open_warnings: Vec<sumi_core::Notice>,
    title_shown: String,
    /// Interface settings (layout, what is shown, scale, recent files).
    pub ui_cfg: UiConfig,
    ui_cfg_saved: UiConfig,
    /// Settings writes of a confirmed SAI import that failed and are retried.
    pending_settings: migrate::PendingSettings,
    ui_cfg_path: std::path::PathBuf,
    pub menu: MenuState,
    pub icons: Option<Icons>,
    /// Sizes for the current interface scale.
    pub metrics: Metrics,
    style_set: bool,
    usage: UsageCache,
    pub fullscreen: bool,
    /// The panel with the keyboard focus (orange frame, as in SAI) and
    /// where the focusable parts were drawn last frame.
    pub focus: layout::Focus,
    pub focus_hit: Vec<(layout::Focus, Rect)>,
    /// The layer panel's own state.
    pub layer_ui: crate::layers::LayerPanel,
    /// The colour and tool panels' own state.
    color_ui: color_panel::ColorPanel,
    pub(crate) scratch_pad: scratchpad::ScratchPad,
    scratch_histories: std::collections::HashMap<u64, scratchpad::BookHistory>,
    floating: floating::Floating,
    pub(crate) reference_views: Vec<reference_views::ReferenceView>,
    next_reference_view: u64,
    pub(crate) reference_images: Vec<reference_images::ReferenceImage>,
    next_reference_image: u64,
    pub(crate) tool_ui: tool_panel::ToolPanel,
    /// The message shown in the notice bubble and since when.
    notice_text: String,
    notice_since: Option<Instant>,
    /// Focus state the window border was last coloured for.
    border_focus: Option<bool>,
    /// Custom tools (copies in the tool grid) and the one in use.
    pub custom_tools: Vec<tools_store::CustomTool>,
    retired_tool_uids: std::collections::HashSet<u64>,
    /// Tool sets after SAI's four (imported SAI tool groups).
    pub extra_sets: Vec<String>,
    /// The key table (快捷键设置) and SAI's defaults (keys the user moved
    /// away are swallowed).
    pub keymap: crate::keymap::Keymap,
    default_keys: crate::keymap::Keymap,
    shortcut_state: shortcut_state::ShortcutState,
    brush_size_drag: Option<brush_preferences::BrushSizeDrag>,
    /// The 快捷键设置 dialog.
    pub keys_dlg: Option<keys_dialog::KeysDialog>,
    /// Names of the SAI assets found (shapes, textures, papers).
    pub assets: assets::AssetLists,
    pub asset_manager: Option<asset_manager::AssetManager>,
    pub about: Option<about::About>,
    pub asset_creation: Option<asset_manager::AssetCreation>,
    pub active_custom: Option<usize>,
    /// Persisted records of the built-in tools.
    pub recorded: tools_store::Recorded,
    pub recalls: std::collections::HashMap<tools_store::ToolSlot, tools_store::Recall>,
    pub(crate) confirm_record: Option<tools_store::ToolSlot>,
    tools_path: std::path::PathBuf,
    tools_saved: tools_store::ToolsFile,
    /// The tool in use before the pen's eraser end took over (restored when
    /// the tip touches again).
    tail_saved: Option<SavedTool>,
    /// The 钢笔图层 tools.
    pub pen: pen::PenState,
    /// Where the last brush stroke ended (layer and point): Shift+click
    /// draws a straight line from there, as in SAI.
    last_stroke_end: Option<(LayerId, StrokePoint)>,
    /// The name of a new, never saved document (新建画布N) and how many
    /// were made.
    pub doc_title: Option<String>,
    pub new_count: u32,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        // SAI's lines are hard pixel edges: no anti-aliased feathering
        cc.egui_ctx
            .tessellation_options_mut(|t| t.feathering = false);
        let ui_cfg_path = UiConfig::path();
        let mut ui_cfg = UiConfig::load_with_language(&ui_cfg_path, |language| {
            // the self-test's checks read Chinese interface text
            if std::env::var_os("SUMI_SELFTEST").is_some() {
                crate::i18n::Lang::Zh
            } else {
                language.resolve()
            }
        });
        // the long test language (see i18n::set_pseudo)
        crate::i18n::set_pseudo(std::env::var_os("SUMI_PSEUDO").is_some());
        crate::startup_timing::mark("App::new");
        sumi_core::text::warm_up_fonts();
        crate::ui::ensure_fonts(&cc.egui_ctx);
        crate::startup_timing::mark("ui fonts");
        let fallback_history = recovery::history_root();
        let mut startup_status = String::new();
        let history_root = match crate::environment::prepare_history_root(
            &mut ui_cfg,
            &ui_cfg_path,
            &fallback_history,
        ) {
            Ok(root) => root,
            Err(error) => {
                startup_status = error;
                crate::environment::selected_history_root(&ui_cfg, &fallback_history)
            }
        };
        sumi_core::parallelism::configure(ui_cfg.cpu_assignment, ui_cfg.cpu_cores);
        if let Err(error) = crate::environment::apply_priority(ui_cfg.process_priority) {
            startup_status = error;
        }
        let book = &ui_cfg.scratch_books[ui_cfg.active_scratch_book];
        let scratch_pad = scratchpad::ScratchPad::load(&book.path(&ui_cfg_path), book.id == 0);
        if let Some(error) = scratch_pad.load_error_text() {
            startup_status = error;
        }
        if let Some(log) = sumi_core::crashlog::take_unreported(&sumi_core::crashlog::log_dir()) {
            let text = crate::i18n::trf(
                "sumi 上次意外退出。错误记录（不含个人信息）已保存至 {path}，报告问题时可附上该文件。",
                &[("path", &log.display())],
            );
            startup_status = if startup_status.is_empty() {
                text
            } else {
                format!("{text} | {startup_status}")
            };
        }
        crate::startup_timing::mark("history, scratch pad");
        let doc = Document::new(1600, 1200, Some(Color::WHITE)).expect("valid default canvas");
        let active_layer = doc.layers[0].id;
        let mut app = App {
            docs: vec![None],
            tabs: docs::Tabs::with_first(0),
            active: 0,
            quit_next: None,
            tab_first: 0,
            view_tab_menu: Default::default(),
            view_tab_drag: None,
            layer_dropped: None,
            views_maximized: true,
            view_window_drag: None,
            extra_regions: Vec::new(),
            last_doc_size: (doc.width, doc.height),
            editor: Editor::new(doc),
            mcp_tools: sumi_mcp::SumiServer::default()
                .with_preset_file(ui_cfg_path.with_file_name("mcp-brush-presets.json")),
            mcp: None,
            mcp_job: None,
            mcp_clients: Default::default(),
            mcp_paused: false,
            mcp_snapshots: 0,
            mcp_last: None,
            view: View::default(),
            needs_fit: true,
            auto_fit: true,
            last_area_size: egui::Vec2::ZERO,
            pending_zoom: None,
            tiles: TileTextures::default(),
            gpu_display: crate::gpu_display::GpuDisplay::new(cc.wgpu_render_state.clone()),
            frame_log: None,
            stale_tiles: HashSet::new(),
            tool: ToolKind::Pencil,
            canvas_tool: None,
            brushes: ToolKind::ALL.iter().map(|t| t.basic_preset()).collect(),
            color: Color::BLACK,
            bg_color: Color::WHITE,
            transparent_paint: false,
            // SAI's bucket starts on 被线条包围的透明区域
            bucket: WandSettings {
                mode: sumi_core::FillMode::Enclosed,
                ..WandSettings::default()
            },
            pick_merged: ui_cfg.initial_pick_merged,
            picking: false,
            saved_state: 0,
            unsaved: None,
            open_queue: Default::default(),
            allow_close: false,
            send_close: false,
            clip: None,
            history_root,
            session: None,
            session_record: true,
            recover: None,
            active_layer,
            edit_mask: false,
            collapsed: HashSet::new(),
            visibility: Default::default(),
            multi: HashSet::new(),
            layer_drag: None,
            stabilizer: Level::default(),
            ruler: Ruler::default(),
            ignore_symmetry: false,
            symm_sequence: 0,
            guide_drag: None,
            grids: persgrid::GridState::default(),
            pers_rulers: Default::default(),
            stroke: None,
            sel_drag: None,
            selection_ellipse: false,
            move_drag: None,
            move_threshold: 0.0,
            move_started: false,
            tool_gestures: Default::default(),
            zoom_drag: None,
            transform: None,
            resample: Mode::default(),
            grid_size: (4, 4),
            grid_kind: GridKind::Lattice,
            perspective: 0.0,
            wand: WandSettings::default(),
            ants: Ants::default(),
            show_selection: true,
            pen_force: None,
            pen_packet: None,
            ver1_input: Default::default(),
            tablet: Default::default(),
            canvas_gesture: None,
            collapse_unassigned: false,
            show_cursor_info: false,
            cursor_canvas: None,
            status: startup_status,
            new_doc: None,
            settings: settings::SettingsDialog::on_startup(
                &ui_cfg_path,
                &ui_cfg,
                migrate_import::sai_found(),
            ),
            filter: None,
            bitmap_export: None,
            filter_worker: None,
            jpeg_export: None,
            blur_sample_outside: false,
            blur_radius: 1.0,
            blur_scale: 0,
            gradient: Default::default(),
            sel_pen: None,
            sel_brushes: default_sel_brushes(),
            grad: None,
            shape_kind: sumi_core::linework::FigureKind::Rectangle,
            shape_drag: None,
            shape_seq: 0,
            text_defaults: text::TextOptions::default(),
            text_edit: None,
            text_clip_probe: None,
            text_fonts: Vec::new(),
            text_drag: None,
            text_seq: 0,
            grow_dlg: None,
            canvas_dlg: None,
            image_dlg: None,
            rename_buf: None,
            canvas_area: Rect::NOTHING,
            selftest: SelfTest::from_env(),
            imported_from: None,
            file: None,
            open_warnings: Vec::new(),
            title_shown: String::new(),
            ui_cfg_saved: ui_cfg.clone(),
            pending_settings: Default::default(),
            ui_cfg,
            ui_cfg_path,
            menu: MenuState::default(),
            icons: Some(Icons::new(&cc.egui_ctx)),
            metrics: Metrics::default(),
            style_set: false,
            usage: UsageCache::default(),
            fullscreen: false,
            focus: layout::Focus::Other,
            focus_hit: Vec::new(),
            layer_ui: crate::layers::LayerPanel::default(),
            color_ui: color_panel::ColorPanel::default(),
            scratch_pad,
            scratch_histories: Default::default(),
            floating: floating::Floating::default(),
            reference_views: Vec::new(),
            next_reference_view: 0,
            reference_images: Vec::new(),
            next_reference_image: 0,
            tool_ui: tool_panel::ToolPanel::default(),
            notice_text: String::new(),
            notice_since: None,
            border_focus: None,
            last_stroke_end: None,
            tail_saved: None,
            pen: pen::PenState::default(),
            custom_tools: Vec::new(),
            retired_tool_uids: Default::default(),
            extra_sets: Vec::new(),
            keymap: crate::keymap::Keymap::defaults(),
            default_keys: crate::keymap::Keymap::defaults(),
            shortcut_state: Default::default(),
            brush_size_drag: None,
            keys_dlg: None,
            assets: assets::AssetLists::default(),
            asset_manager: None,
            about: None,
            asset_creation: None,
            active_custom: None,
            recorded: tools_store::Recorded::default(),
            recalls: Default::default(),
            confirm_record: None,
            tools_path: tools_store::ToolsFile::path(),
            tools_saved: tools_store::ToolsFile::default(),
            doc_title: None,
            new_count: 1,
        };
        crate::startup_timing::mark("App fields");
        app.load_keymap();
        if let Some(f) = tools_store::ToolsFile::load(&app.tools_path) {
            app.restore_tools(f);
        } else {
            app.ensure_builtin_presets();
            app.tools_saved = app.tools_snapshot();
        }
        app.tablet.configure(
            app.ui_cfg.tablet_mouse_mode,
            app.ui_cfg.tablet_mouse_speed,
            app.ui_cfg.min_pressure,
        );
        crate::startup_timing::mark("tools");
        app.apply_asset_roots();
        crate::startup_timing::mark("assets");
        app.start_history();
        app.restore_reference_images();
        crate::startup_timing::mark("history, references");
        if app.ui_cfg.mcp_enabled {
            app.set_mcp_enabled(true, &cc.egui_ctx);
        }
        app
    }
}

/// A tool choice to come back to: brush kind, custom tool, canvas tool,
/// selection pen.
type SavedTool = (ToolKind, Option<u64>, Option<CanvasTool>, Option<bool>);
