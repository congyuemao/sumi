//! Interface settings kept between runs (panel layout, what is shown, the
//! interface scale, recent files): `%APPDATA%\sumi\ui.json`. The self-test
//! keeps its own copy in its output folder.
//! Swatch set selection and management follow GrazySAI, paint-app/src/main.rs,
//! commit 0dece6f (MIT, Copyright (c) 2026 grazyping). See THIRD-PARTY-NOTICES.md.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::theme::UiScale;
use crate::i18n::{tr, trf};
use crate::settings_file::{self, Repair, remap_index};

#[path = "swatch.rs"]
mod swatch;
pub use swatch::{MAX_SWATCH_SETS, SwatchSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabletApi {
    #[default]
    WindowsInk,
    WinTab,
    WinTabVer1,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rendering {
    #[default]
    Cpu,
    Auto,
    LowPower,
    HighPerformance,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessPriority {
    #[default]
    Normal,
    AboveNormal,
    High,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HsvMode {
    #[default]
    VHsv,
    Hsl,
    Hsv,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SwatchSize {
    // The captured size menu shows Large selected (12 columns in the full panel).
    #[default]
    Large,
    Medium,
    Small,
}

/// SAI stores named scratch rasters separately. Sumi retains its original
/// PNG for book zero and uses numeric filenames for additional books.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScratchBook {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub group: usize,
}

impl ScratchBook {
    pub fn path(&self, config: &Path) -> PathBuf {
        if self.id == 0 {
            config.with_file_name("scratchpad.png")
        } else {
            config.with_file_name(format!("scratchpad-{}.png", self.id))
        }
    }
}

pub const MAX_SCRATCH_BOOKS: usize = 256;

/// Independent reference windows; coordinates and sizes are egui points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReferenceImageConfig {
    pub path: PathBuf,
    pub position: Option<[f32; 2]>,
    pub size: [f32; 2],
    pub zoom: f32,
    pub offset: [f32; 2],
    pub fit: bool,
    pub mirror: bool,
    pub grayscale: bool,
    pub on_top: bool,
}

impl Default for ReferenceImageConfig {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            position: None,
            size: [480.0, 360.0],
            zoom: 1.0,
            offset: [0.0; 2],
            fit: true,
            mirror: false,
            grayscale: false,
            on_top: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanvasPreset {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
}

impl CanvasPreset {
    pub fn valid(&self) -> bool {
        let side = 1..=sumi_core::document::MAX_SIDE;
        !self.name.trim().is_empty()
            && side.contains(&self.width)
            && side.contains(&self.height)
            && (1.0..=10_000.0).contains(&self.dpi)
    }

    fn defaults() -> Vec<Self> {
        [
            (512, 512, 72.0),
            (1024, 1024, 72.0),
            (1600, 1200, 96.0),
            (1920, 1080, 72.0),
            (2480, 3508, 300.0),
            (3508, 4961, 300.0),
            (2894, 4093, 350.0),
            (4093, 5787, 350.0),
        ]
        .into_iter()
        .map(|(width, height, dpi)| Self {
            name: trf(
                "{width} × {height} - {dpi}ppi",
                &[
                    ("width", &width),
                    ("height", &height),
                    ("dpi", &format_args!("{dpi:.0}")),
                ],
            ),
            width,
            height,
            dpi,
        })
        .collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewerSort {
    #[default]
    Name,
    Extension,
    Modified,
    ExtensionModified,
}

/// Folder nodes organize shortcuts in the viewer without creating disk directories.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileBookmark {
    Link {
        name: String,
        target: PathBuf,
    },
    Folder {
        name: String,
        children: Vec<FileBookmark>,
    },
}

impl FileBookmark {
    pub fn name(&self) -> &str {
        match self {
            Self::Link { name, .. } | Self::Folder { name, .. } => name,
        }
    }
}

/// The tool grid's default height at 100% scale (four rows of cells).
pub const TOOL_GRID_HEIGHT: f32 = 135.0;
/// The lowest tool grid: one row of 34-px cells inside its 2-px frame.
pub const TOOL_GRID_MIN: f32 = 39.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub tablet_api: TabletApi,
    pub tablet_mouse_mode: bool,
    pub tablet_mouse_speed: u16,
    pub mcp_enabled: bool,
    pub rendering: Rendering,
    pub scale: UiScale,
    pub history_spill: bool,
    pub keep_history: bool,
    pub keep_unsaved_history: bool,
    pub reopen_history: bool,
    pub space_pan: bool,
    pub alt_pick: bool,
    /// Initial eyedropper source, including the Ver.1 compatibility setting.
    pub initial_pick_merged: bool,
    /// SAI uses the same two thresholds for marquee and move.
    pub move_distance: u8,
    pub pick_distance: u8,
    pub zoom_distance: u8,
    pub spring_tool: bool,
    pub spring_group: bool,
    pub spring_color: bool,
    pub spring_function: bool,
    pub spring_drag: bool,
    pub spring_min_ms: u32,
    pub repeat_tool: bool,
    pub repeat_group: bool,
    pub modifier_suppress_ms: u32,
    pub process_priority: ProcessPriority,
    /// SAI's "CPU 分配方式"; see `sumi_core::parallelism`.
    pub cpu_assignment: sumi_core::parallelism::CpuAssignment,
    /// Physical cores used with the system-assigned mode; zero = all.
    pub cpu_cores: usize,
    pub history_directory: Option<PathBuf>,
    /// Applied at startup, before any history session is opened.
    pub pending_history_directory: Option<PathBuf>,
    pub alt_space_system_menu: bool,
    pub allow_hidden_layer_adjustments: bool,
    pub merge_clipping_without_mask: bool,
    pub legacy_scroll_range: bool,
    /// SAI's OptPrfBrCtl_V1Fealing, inherited by tools with tfmode=0.
    pub ver1_stroke_taper: bool,
    pub stabilized_brush_circle: bool,
    pub actual_brush_circle: bool,
    pub relative_brush_size: bool,
    pub extra_blend_modes: bool,
    pub common_blend_names: bool,
    pub use_file_viewer: bool,
    pub filesystem_paths: bool,
    pub viewer_details: bool,
    pub viewer_tree_width: f32,
    pub viewer_sort: ViewerSort,
    pub file_bookmarks: Vec<FileBookmark>,
    pub remember_open_folder: bool,
    pub remember_export_folder: bool,
    pub last_open_folder: Option<PathBuf>,
    pub last_export_folder: Option<PathBuf>,
    pub navigator_max_width: f32,
    pub navigator_max_height: f32,
    pub disable_double_click: bool,
    pub keep_floating_panels: bool,
    pub reverse_wheel: bool,
    pub wheel_center: bool,
    pub reset_view_fit: bool,
    pub hide_nav_frame: bool,
    pub history_steps: usize,
    pub history_memory_mb: usize,
    pub history_days: u32,
    pub unsaved_history_days: u32,
    pub fit_margin: f32,
    /// Selection erosion's saved canvas-edge flag (SAI's erosion dialog).
    pub shrink_canvas_border: bool,

    // 显示操作面板
    pub show_navigator: bool,
    pub show_layers: bool,
    pub show_color: bool,
    pub show_tools: bool,
    pub show_quick_bar: bool,
    pub show_view_tabs: bool,
    pub show_status_bar: bool,
    pub show_scroll_bars: bool,
    pub show_wheel: bool,
    pub show_rgb: bool,
    pub show_hsv: bool,
    pub show_mid_bars: bool,
    pub show_swatches: bool,
    pub show_scratchpad: bool,
    /// The scratch pad has its own size, independent of the canvas brush.
    pub scratchpad_size: f32,
    pub canvas_presets: Vec<CanvasPreset>,
    pub scratch_books: Vec<ScratchBook>,
    pub active_scratch_book: usize,
    /// Group zero is the permanent unfiled group in both SAI catalogs.
    pub scratch_groups: Vec<String>,
    pub swatch_groups: Vec<String>,
    pub show_brush_preview: bool,
    /// 显示所有的操作面板 (Tab).
    pub show_all_panels: bool,
    // panel groups on the right
    pub nav_layer_right: bool,
    pub color_tool_right: bool,
    /// Column widths and the navigator height, in physical pixels (SAI
    /// keeps them in physical pixels too).
    pub nav_layer_width: f32,
    pub color_tool_width: f32,
    pub navigator_height: f32,
    // brush cursor and size list
    pub size_circle: bool,
    pub dot_cursor: bool,
    pub size_numbers_only: bool,
    pub size_list_on_top: bool,
    pub hsv_mode: HsvMode,
    pub swatch_size: SwatchSize,
    /// Heights at 100% scale. Zero fits the swatch grid to its default rows.
    pub swatch_height: f32,
    pub scratchpad_height: f32,
    /// The tool grid's height at 100% scale, set with the splitter under it.
    pub tool_grid_height: f32,
    /// The brush size list's height at 100% scale when it is above the
    /// brush settings (set with its splitter); zero is its default rows.
    pub size_list_height: f32,
    #[serde(default)]
    pub recent: Vec<PathBuf>,
    /// Legacy single palette. Loading moves its cells, including holes, into the first set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub swatches: Vec<Option<[u8; 3]>>,
    pub swatch_sets: Vec<SwatchSet>,
    pub active_swatch_set: usize,
    pub color_history: Vec<[u8; 3]>,
    pub mid_bars: Vec<[[u8; 3]; 2]>,
    /// 分离操作面板: navigator, layers, colour, tools as floating windows,
    /// and each one's window rectangle (x, y, w, h; physical pixels; zero
    /// size = not placed yet).
    pub detached: [bool; 4],
    pub float_rects: [[f32; 4]; 4],
    pub reference_images: Vec<ReferenceImageConfig>,
    /// 设置 → 数位板 → 绘制的最小笔压 (0..=0.5): pressure below it counts
    /// as none, the rest is stretched to the full range.
    pub min_pressure: f32,
    /// Use the eraser while the pen's eraser end is on the tablet.
    pub pen_tail_eraser: bool,
    /// Folders with SAI's assets (its `settings` folder, or an install's
    /// `init` folder): brush shapes, brush textures, paper. Empty: SAI 2's
    /// own user folder in 文档.
    pub sai_assets: Vec<std::path::PathBuf>,
    /// 设置 → 首选项 → 语言: the interface language.
    pub language: crate::i18n::LanguageSetting,
}

impl Default for UiConfig {
    fn default() -> Self {
        UiConfig {
            tablet_api: TabletApi::WindowsInk,
            tablet_mouse_mode: false,
            tablet_mouse_speed: 100,
            mcp_enabled: false,
            rendering: Rendering::Cpu,
            scale: UiScale::Auto,
            history_spill: true,
            keep_history: true,
            keep_unsaved_history: true,
            reopen_history: true,
            space_pan: true,
            alt_pick: true,
            initial_pick_merged: true,
            // SAI 2 defaults the move, pick and zoom distances to 16.
            move_distance: 16,
            pick_distance: 16,
            zoom_distance: 16,
            spring_tool: false,
            spring_group: false,
            spring_color: false,
            spring_function: false,
            spring_drag: false,
            spring_min_ms: 250,
            repeat_tool: false,
            repeat_group: false,
            modifier_suppress_ms: 300,
            process_priority: ProcessPriority::Normal,
            cpu_assignment: Default::default(),
            cpu_cores: 0,
            history_directory: None,
            pending_history_directory: None,
            alt_space_system_menu: false,
            allow_hidden_layer_adjustments: false,
            merge_clipping_without_mask: false,
            legacy_scroll_range: false,
            ver1_stroke_taper: false,
            stabilized_brush_circle: false,
            actual_brush_circle: false,
            relative_brush_size: false,
            extra_blend_modes: false,
            common_blend_names: false,
            use_file_viewer: true,
            filesystem_paths: false,
            viewer_details: false,
            viewer_tree_width: 190.,
            viewer_sort: ViewerSort::Name,
            file_bookmarks: Vec::new(),
            remember_open_folder: false,
            remember_export_folder: false,
            last_open_folder: None,
            last_export_folder: None,
            navigator_max_width: 512.0,
            navigator_max_height: 512.0,
            disable_double_click: false,
            keep_floating_panels: true,
            reverse_wheel: false,
            wheel_center: false,
            reset_view_fit: true,
            hide_nav_frame: false,
            history_steps: 200,
            history_memory_mb: 1024,
            history_days: 30,
            unsaved_history_days: 7,
            fit_margin: 32.0,
            shrink_canvas_border: false,

            show_navigator: true,
            show_layers: true,
            show_color: true,
            show_tools: true,
            show_quick_bar: true,
            show_view_tabs: true,
            show_status_bar: true,
            show_scroll_bars: true,
            show_wheel: true,
            show_rgb: false,
            show_hsv: false,
            show_mid_bars: false,
            show_swatches: false,
            show_scratchpad: false,
            scratchpad_size: 50.0,
            canvas_presets: CanvasPreset::defaults(),
            scratch_books: vec![ScratchBook {
                id: 0,
                name: tr("便签薄1").into(),
                group: 0,
            }],
            active_scratch_book: 0,
            scratch_groups: Vec::new(),
            swatch_groups: Vec::new(),
            show_brush_preview: true,
            show_all_panels: true,
            nav_layer_right: false,
            color_tool_right: false,
            nav_layer_width: 250.0,
            color_tool_width: 201.0,
            navigator_height: 225.0,
            size_circle: true,
            dot_cursor: false,
            size_numbers_only: false,
            size_list_on_top: false,
            hsv_mode: HsvMode::VHsv,
            swatch_size: SwatchSize::default(),
            swatch_height: 0.0,
            scratchpad_height: 112.0,
            tool_grid_height: TOOL_GRID_HEIGHT,
            size_list_height: 0.0,
            recent: Vec::new(),
            swatches: Vec::new(),
            swatch_sets: vec![SwatchSet::new(tr("色板1").into(), SwatchSize::default())],
            active_swatch_set: 0,
            color_history: Vec::new(),
            mid_bars: vec![[[255; 3]; 2]; 4],
            detached: [false; 4],
            float_rects: [[0.0; 4]; 4],
            reference_images: Vec::new(),
            min_pressure: 0.0,
            pen_tail_eraser: true,
            sai_assets: Vec::new(),
            language: crate::i18n::LanguageSetting::Auto,
        }
    }
}

/// How many recent files 最近所用文件 lists.
pub const RECENT_MAX: usize = 10;
pub const MAX_REFERENCE_IMAGES: usize = 16;

/// The largest window side taken from the file, in points: more than any
/// desktop, and below the size of a texture the graphics card cannot make.
const MAX_WINDOW_SIDE: f32 = 8192.0;
/// The farthest window position taken from the file: desktops of several
/// screens stay well inside it.
const MAX_WINDOW_OFFSET: f32 = 100_000.0;

/// Whether a window can be made at this place and size.
fn window_fits(position: [f32; 2], size: [f32; 2]) -> bool {
    position
        .iter()
        .all(|v| v.is_finite() && v.abs() <= MAX_WINDOW_OFFSET)
        && size.iter().all(|v| (0.0..=MAX_WINDOW_SIDE).contains(v))
}

/// Repair children before deserializing the folder that contains them.
fn repair_bookmarks(repair: &mut Repair, object: &mut serde_json::Value, field: &str) {
    if let Some(items) = object
        .get_mut(field)
        .and_then(serde_json::Value::as_array_mut)
    {
        for item in items {
            if let Some(folder) = item.get_mut("Folder") {
                repair_bookmarks(repair, folder, "children");
            }
        }
    }
    repair.list::<FileBookmark>(object, field);
}

impl UiConfig {
    /// Apply the supported Ver.1 compatibility options.
    pub(crate) fn restore_ver1_operations(&mut self) {
        self.spring_tool = true;
        self.spring_min_ms = 250;
        self.modifier_suppress_ms = 300;
        self.reverse_wheel = true;
        self.legacy_scroll_range = true;
        // The Ver.1 checkbox also enables stroke taper, the sixth setting in SAI 2.
        self.ver1_stroke_taper = true;
    }

    /// The settings in `bytes`, for the tests of single entries.
    #[cfg(test)]
    fn decode(bytes: &[u8]) -> serde_json::Result<Self> {
        Self::decode_with(bytes, &mut Repair::new(None))
    }

    /// The settings in `bytes`; `repair` learns what had to be left out.
    /// Fails only for text that is not a JSON object at all.
    fn decode_with(bytes: &[u8], repair: &mut Repair) -> serde_json::Result<Self> {
        let mut cfg = Self::decode_entries(settings_file::json_text(bytes), repair)?;
        if cfg.scratch_books.len() <= MAX_SCRATCH_BOOKS {
            let mut seen = std::collections::HashSet::new();
            let mut active = cfg.active_scratch_book;
            let mut original = 0;
            cfg.scratch_books.retain_mut(|book| {
                let keep = !book.name.trim().is_empty() && seen.insert(book.id);
                if !keep {
                    repair.note(
                        format_args!("scratch_books[{original}]"),
                        &"空名称或重复编号", // i18n: keep
                    );
                    if original == cfg.active_scratch_book {
                        active = 0;
                    } else if original < cfg.active_scratch_book {
                        active = active.saturating_sub(1);
                    }
                }
                if book.group > cfg.scratch_groups.len() {
                    book.group = 0;
                }
                original += 1;
                keep
            });
            if cfg.scratch_books.is_empty() {
                cfg.scratch_books = Self::default().scratch_books;
            }
            cfg.active_scratch_book = active.min(cfg.scratch_books.len() - 1);
        }
        for set in &mut cfg.swatch_sets {
            if set.group > cfg.swatch_groups.len() {
                set.group = 0;
            }
            let name_of_set = &set.name;
            set.names.retain(|i, name| {
                let valid = set.cells.get(*i).is_some_and(Option::is_some)
                    && name.encode_utf16().count() <= 50;
                if !valid {
                    repair.note(
                        format_args!("swatch_sets {name_of_set:?} names[{i}]"),
                        &"无效槽位或名称", // i18n: keep
                    );
                }
                valid
            });
        }
        cfg.canvas_presets.retain(|preset| {
            let valid = preset.valid();
            if !valid {
                repair.note(
                    format_args!("canvas_presets {:?}", preset.name),
                    &"无效尺寸预设", // i18n: keep
                );
            }
            valid
        });
        cfg.bring_into_range();
        Ok(cfg)
    }

    fn decode_entries(bytes: &[u8], repair: &mut Repair) -> serde_json::Result<Self> {
        if let Ok(cfg) = serde_json::from_slice(bytes) {
            return Ok(cfg);
        }
        // serde_json reports some wrong-typed entries (e.g. `false` where an
        // enum is expected) as syntax errors. Any well-formed JSON object
        // goes through the per-entry repair below; only malformed JSON fails.
        let mut json: serde_json::Value = serde_json::from_slice(bytes)?;
        if !json.is_object() {
            return serde_json::from_value(json);
        }
        repair.list::<CanvasPreset>(&mut json, "canvas_presets");
        repair_bookmarks(repair, &mut json, "file_bookmarks");
        if let Some(sets) = json
            .get_mut("swatch_sets")
            .and_then(serde_json::Value::as_array_mut)
        {
            for set in sets {
                let discarded =
                    repair.slots::<Option<[u8; 3]>>(set, "cells", &serde_json::Value::Null);
                if let Some(names) = set
                    .get_mut("names")
                    .and_then(serde_json::Value::as_object_mut)
                {
                    for i in discarded {
                        names.remove(&i.to_string());
                    }
                }
            }
        }
        for (groups, entries, active) in [
            ("scratch_groups", "scratch_books", "active_scratch_book"),
            ("swatch_groups", "swatch_sets", "active_swatch_set"),
        ] {
            let removed = repair.list::<String>(&mut json, groups);
            let discarded = if entries == "scratch_books" {
                repair.list::<ScratchBook>(&mut json, entries)
            } else {
                repair.list::<SwatchSet>(&mut json, entries)
            };
            if let Some(rows) = json
                .get_mut(entries)
                .and_then(serde_json::Value::as_array_mut)
            {
                for row in rows.iter_mut() {
                    if let Some(group) = row.get_mut("group") {
                        remap_index(group, &removed, 1);
                    }
                }
                if rows.is_empty() && !discarded.is_empty() && entries == "scratch_books" {
                    json.as_object_mut().unwrap().remove(entries);
                }
            }
            if let Some(index) = json.get_mut(active) {
                remap_index(index, &discarded, 0);
            }
        }
        for key in ["recent", "sai_assets"] {
            repair.list::<PathBuf>(&mut json, key);
        }
        repair.list::<ReferenceImageConfig>(&mut json, "reference_images");
        repair.list::<[u8; 3]>(&mut json, "color_history");
        repair.list::<[[u8; 3]; 2]>(&mut json, "mid_bars");
        // These arrays are indexed by panel or palette position. Preserve holes.
        repair.slots::<Option<[u8; 3]>>(&mut json, "swatches", &serde_json::Value::Null);
        repair.slots::<bool>(&mut json, "detached", &false.into());
        repair.slots::<[f32; 4]>(
            &mut json,
            "float_rects",
            &serde_json::json!([0.0, 0.0, 0.0, 0.0]),
        );
        // Whatever is still wrong costs its own setting only.
        repair.fields::<Self>(&mut json);
        serde_json::from_value(json)
    }

    /// Numbers a window or panel can be made with. A number beyond `f32`
    /// arrives here as infinity, and infinity would be saved as `null`.
    /// Where a setting is used it is limited again to what fits at that
    /// moment; these bounds only keep the stored values sane.
    fn bring_into_range(&mut self) {
        let default = Self::default();
        for (value, range, fallback) in [
            (
                &mut self.viewer_tree_width,
                0.0..=MAX_WINDOW_SIDE,
                default.viewer_tree_width,
            ),
            (
                &mut self.navigator_max_width,
                0.0..=MAX_WINDOW_SIDE,
                default.navigator_max_width,
            ),
            (
                &mut self.navigator_max_height,
                0.0..=MAX_WINDOW_SIDE,
                default.navigator_max_height,
            ),
            (&mut self.fit_margin, 0.0..=1000.0, default.fit_margin),
            (
                &mut self.scratchpad_size,
                1.0..=100.0,
                default.scratchpad_size,
            ),
            (
                &mut self.nav_layer_width,
                0.0..=MAX_WINDOW_SIDE,
                default.nav_layer_width,
            ),
            (
                &mut self.color_tool_width,
                0.0..=MAX_WINDOW_SIDE,
                default.color_tool_width,
            ),
            (
                &mut self.navigator_height,
                0.0..=MAX_WINDOW_SIDE,
                default.navigator_height,
            ),
            (&mut self.swatch_height, 0.0..=512.0, default.swatch_height),
            (
                &mut self.scratchpad_height,
                0.0..=512.0,
                default.scratchpad_height,
            ),
            (
                &mut self.tool_grid_height,
                0.0..=MAX_WINDOW_SIDE,
                default.tool_grid_height,
            ),
            (
                &mut self.size_list_height,
                0.0..=MAX_WINDOW_SIDE,
                default.size_list_height,
            ),
            (&mut self.min_pressure, 0.0..=0.5, default.min_pressure),
        ] {
            if !range.contains(value) {
                *value = fallback;
            }
        }
        for rect in &mut self.float_rects {
            let [x, y, w, h] = *rect;
            if !window_fits([x, y], [w, h]) {
                *rect = [0.0; 4]; // not placed yet
            }
        }
        for image in &mut self.reference_images {
            let default = ReferenceImageConfig::default();
            if !window_fits([0.0; 2], image.size) {
                image.size = default.size;
            }
            image.position = image.position.filter(|p| window_fits(*p, [0.0; 2]));
            if !(image.zoom.is_finite() && image.offset.iter().all(|v| v.is_finite())) {
                (image.zoom, image.offset, image.fit) = (default.zoom, default.offset, true);
            }
        }
    }

    fn within_limits(&self) -> bool {
        (1..=MAX_SCRATCH_BOOKS).contains(&self.scratch_books.len())
            && self.active_scratch_book < self.scratch_books.len()
            && self.scratch_groups.len() <= 256
            && self.swatch_groups.len() <= 256
            && self
                .scratch_books
                .iter()
                .all(|book| !book.name.trim().is_empty() && book.group <= self.scratch_groups.len())
            && self
                .swatch_sets
                .iter()
                .all(|set| set.group <= self.swatch_groups.len())
            && self
                .scratch_books
                .iter()
                .map(|book| book.id)
                .collect::<std::collections::HashSet<_>>()
                .len()
                == self.scratch_books.len()
            && self.recent.len() <= 1024
            && self.swatches.len() <= 4096
            && self.swatch_sets.len() <= MAX_SWATCH_SETS
            && self.swatch_sets.iter().all(SwatchSet::within_limits)
            && self.color_history.len() <= 1024
            && self.mid_bars.len() <= 64
            && self.reference_images.len() <= MAX_REFERENCE_IMAGES
            && self.sai_assets.len() <= 64
    }

    pub fn path() -> PathBuf {
        if let Some(dir) = std::env::var_os("SUMI_SELFTEST") {
            return PathBuf::from(dir).join("ui.json");
        }
        if let Some(p) = std::env::var_os("SUMI_UI_CONFIG") {
            return PathBuf::from(p);
        }
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("sumi").join("ui.json")
    }

    /// The saved settings, or the defaults when there are none (or they
    /// cannot be read).
    pub fn load(path: &Path) -> UiConfig {
        Self::load_with_language(path, |_| crate::i18n::lang())
    }

    pub(crate) fn load_with_language(
        path: &Path,
        choose_language: impl FnOnce(crate::i18n::LanguageSetting) -> crate::i18n::Lang,
    ) -> UiConfig {
        // An unreadable file starts with the defaults; `read` has noted that
        // it must be copied before anything is saved over it.
        let bytes = settings_file::read(path).unwrap_or_default();
        let decode = |log| {
            let mut repair = Repair::new(log);
            let Some(bytes) = &bytes else {
                return (Self::default(), false);
            };
            match Self::decode_with(bytes, &mut repair) {
                Ok(config) if config.within_limits() => (config, repair.dropped),
                // `save` refuses to touch a file over the limits.
                Ok(_) => (Self::default(), true),
                Err(error) => {
                    repair.note(format_args!("(whole file)"), &error);
                    (Self::default(), true)
                }
            }
        };
        let (mut config, incomplete) = decode(Some("ui.json"));
        if incomplete {
            settings_file::mark_partly_read(path);
        }
        let language = choose_language(config.language);
        if language != crate::i18n::lang() {
            crate::i18n::set_lang(language);
            // Serde fills missing fields from Default. Recreate those names
            // in the startup language while preserving every name in the file.
            (config, _) = decode(None);
        }
        if config.swatch_sets.is_empty() {
            config
                .swatch_sets
                .push(SwatchSet::new(tr("色板1").into(), config.swatch_size));
        }
        config.ensure_swatch_sets();
        let recent = std::mem::take(&mut config.recent);
        for file in recent.iter().rev() {
            config.add_recent(file);
        }
        config
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        // The next start would refuse such a file as a whole, use the
        // defaults and never save again: keep the last good one instead.
        let over_limits = || std::io::Error::other(tr("设置集合超过数量限制，未覆盖原文件"));
        if !self.within_limits() {
            return Err(over_limits());
        }
        // Startup defaults must not replace a file rejected for its limits.
        if path.exists() {
            let bytes = sumi_core::io::read_small_file(path).map_err(|_| {
                std::io::Error::other(tr("设置文件无法读取或超过 16 MiB，未覆盖原文件"))
            })?;
            // Judge the file as it is now, not as it was at the start: it may
            // have been edited, or never been loaded by this process.
            let mut repair = Repair::new(None);
            match Self::decode_with(&bytes, &mut repair) {
                Ok(c) if !c.within_limits() => return Err(over_limits()),
                Ok(_) if !repair.dropped => {}
                _ => settings_file::mark_partly_read(path),
            }
        }
        let mut json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        // Large named palettes must still fit the same bound used at startup.
        if json.len() as u64 > sumi_core::io::MAX_SETTINGS_BYTES {
            json = serde_json::to_vec(self).map_err(std::io::Error::other)?;
            if json.len() as u64 > sumi_core::io::MAX_SETTINGS_BYTES {
                return Err(std::io::Error::other(tr("设置超过 16 MiB，未覆盖原文件")));
            }
        }
        settings_file::replace(path, &json)
    }

    /// Put `file` at the top of the recent list.
    pub fn add_recent(&mut self, file: &Path) {
        self.recent.retain(|p| {
            if cfg!(windows) {
                p.to_string_lossy().to_lowercase() != file.to_string_lossy().to_lowercase()
            } else {
                p != file
            }
        });
        self.recent.insert(0, file.to_path_buf());
        self.recent.truncate(RECENT_MAX);
    }
}

/// Filename with escaped menu mnemonic markers.
pub fn recent_label(p: &Path) -> String {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    name.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_ui_settings_fall_back_without_overwriting() {
        let path = std::env::temp_dir().join(format!("sumi-ui-limits-{}.json", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(sumi_core::io::MAX_SETTINGS_BYTES + 1).unwrap();
        drop(file);
        let default = UiConfig::load(&path);
        assert_eq!(default, UiConfig::default());
        assert!(default.save(&path).is_err());
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            sumi_core::io::MAX_SETTINGS_BYTES + 1
        );
        let config = UiConfig {
            reference_images: vec![ReferenceImageConfig::default(); MAX_REFERENCE_IMAGES + 1],
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&config).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(UiConfig::load(&path), UiConfig::default());
        assert!(default.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn review_damaged_preset_preserves_unrelated_settings() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/codex");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("review-damaged-preset-{}.json", std::process::id()));
        let input =
            br#"{"show_navigator":false,"canvas_presets":[{"name":"A","width":4,"height":4}]}"#;
        std::fs::write(&path, input).unwrap();
        let mut loaded = UiConfig::load(&path);
        loaded.show_status_bar = !loaded.show_status_bar;
        let _ = loaded.save(&path);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(saved["show_navigator"].as_bool(), Some(false));
    }

    #[test]
    fn damaged_catalog_entries_keep_selection_and_settings() {
        let cfg = UiConfig::decode(br#"{"scratch_books":[false,{"id":9,"name":"B","group":2}],"scratch_groups":[false,"G"],"active_scratch_book":1,"reference_images":[false,{"zoom":2.0}],"swatch_sets":[false,{"name":"A","size":"Large","cells":[]}],"canvas_presets":[false,{"name":"P","width":4,"height":4,"dpi":72}]}"#).unwrap();
        assert!(cfg.within_limits());
        assert_eq!(
            (
                cfg.active_scratch_book,
                cfg.scratch_books[0].id,
                cfg.scratch_books[0].group
            ),
            (0, 9, 1)
        );
        assert_eq!(cfg.reference_images[0].zoom, 2.);
        assert_eq!(cfg.swatch_sets[0].name, "A");
        assert_eq!(cfg.canvas_presets[0].name, "P");
    }

    #[test]
    fn damaged_palette_cell_preserves_neighbor_and_name() {
        let cfg = UiConfig::decode(br#"{"swatch_sets":[{"name":"S","size":"Large","cells":[false,[10,20,30]],"names":{"0":"bad","1":"good"}}],"scratch_books":[{"id":1,"name":""},{"id":7,"name":"B"}],"active_scratch_book":1,"show_navigator":false}"#).unwrap();
        let set = &cfg.swatch_sets[0];
        assert_eq!(set.cells, [None, Some([10, 20, 30])]);
        assert_eq!(set.names.len(), 1);
        assert_eq!(set.names[&1], "good");
        assert_eq!(cfg.scratch_books[cfg.active_scratch_book].id, 7);
        assert!(!cfg.show_navigator);
    }

    #[test]
    fn broken_config_is_backed_up_before_first_save() {
        let path = std::env::temp_dir().join(format!("sumi-ui-broken-{}.json", std::process::id()));
        let backup = settings_file::broken_path(&path);
        std::fs::write(&path, b"{broken").unwrap();
        std::fs::write(&backup, b"previous").unwrap();
        let cfg = UiConfig::load(&path);
        assert_eq!(std::fs::read(&backup).unwrap(), b"previous");
        cfg.save(&path).unwrap();
        cfg.save(&path).unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), b"{broken");
        assert_eq!(UiConfig::load(&path), cfg);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(backup).unwrap();
    }

    #[test]
    fn canvas_presets_load_from_legacy_settings_and_round_trip_an_empty_list() {
        let path =
            std::env::temp_dir().join(format!("sumi-canvas-presets-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"mcp_enabled":true}"#).unwrap();
        let mut cfg = UiConfig::load(&path);
        assert!(cfg.mcp_enabled);
        assert_eq!(cfg.canvas_presets, CanvasPreset::defaults());
        cfg.canvas_presets.truncate(1);
        cfg.canvas_presets[0] = CanvasPreset {
            name: "封面".into(),
            width: 350,
            height: 205,
            dpi: 123.5,
        };
        cfg.save(&path).unwrap();
        assert_eq!(UiConfig::load(&path), cfg);
        cfg.canvas_presets.clear();
        cfg.save(&path).unwrap();
        assert_eq!(UiConfig::load(&path), cfg);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn recent_limit_order_and_case() {
        let mut config = UiConfig::default();
        for i in 0..12 {
            config.add_recent(Path::new(&format!("C:/art/{i}.png")));
        }
        assert_eq!(config.recent.len(), RECENT_MAX);
        assert_eq!(config.recent.last().unwrap(), Path::new("C:/art/2.png"));
        config.add_recent(Path::new("C:/art/5.png"));
        assert_eq!(config.recent[0], Path::new("C:/art/5.png"));
        assert_eq!(config.recent.len(), RECENT_MAX);
        config.add_recent(Path::new("C:/ART/5.PNG"));
        assert_eq!(
            config
                .recent
                .iter()
                .filter(|p| p.to_string_lossy().eq_ignore_ascii_case("C:/art/5.png"))
                .count(),
            if cfg!(windows) { 1 } else { 2 }
        );
        assert_eq!(recent_label(Path::new("C:/art/A & B.png")), "A && B.png");
    }

    #[test]
    fn round_trip_and_partial_files() {
        let dir = std::env::temp_dir().join(format!("sumi-ui-config-{}", std::process::id()));
        let path = dir.join("ui.json");
        let mut c = UiConfig {
            rendering: Rendering::HighPerformance,
            ver1_stroke_taper: true,
            nav_layer_right: true,
            nav_layer_width: 300.0,
            ..Default::default()
        };
        c.add_recent(Path::new("C:/a/b.sai2"));
        c.add_recent(Path::new("C:/a/c.sai2"));
        c.add_recent(Path::new("C:/a/b.sai2"));
        assert_eq!(c.recent[0], PathBuf::from("C:/a/b.sai2"));
        assert_eq!(c.recent.len(), 2);
        c.save(&path).unwrap();
        assert_eq!(UiConfig::load(&path), c);
        // a file from an older version with fewer fields still loads
        std::fs::write(&path, r#"{"show_navigator": false}"#).unwrap();
        let old = UiConfig::load(&path);
        assert!(!old.mcp_enabled);
        assert!(!old.ver1_stroke_taper);
        assert_eq!(old.rendering, Rendering::Cpu);
        assert!(!old.show_navigator && old.show_layers);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(
            recent_label(Path::new("C:/Desktop/untitled.sai2")),
            "untitled.sai2"
        );
    }

    #[test]
    fn nested_bookmark_repair_backs_up_the_original_once() {
        let path =
            std::env::temp_dir().join(format!("sumi-ui-bookmark-{}.json", std::process::id()));
        let bytes = br#"{"file_bookmarks":[{"Folder":{"name":"outer","children":[{"Folder":{"name":"inner","children":[false]}}]}}]}"#;
        std::fs::write(&path, bytes).unwrap();
        let cfg = UiConfig::load(&path);
        let [FileBookmark::Folder { children, .. }] = cfg.file_bookmarks.as_slice() else {
            panic!("outer folder missing")
        };
        assert!(
            matches!(children.as_slice(), [FileBookmark::Folder { name, children }] if name == "inner" && children.is_empty())
        );
        cfg.save(&path).unwrap();
        cfg.save(&path).unwrap();
        let backup = settings_file::broken_path(&path);
        assert_eq!(std::fs::read(&backup).unwrap(), bytes);
        assert_eq!(UiConfig::load(&path).file_bookmarks, cfg.file_bookmarks);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(backup).unwrap();
    }

    #[test]
    fn bad_nested_bookmark_preserves_its_sibling() {
        let bytes = br#"{"file_bookmarks":[{"Folder":{"name":"art","children":[
            {"Link":{"name":"keep","target":"draft.sai2"}},
            {"Link":{"name":"damaged"}}
        ]}}]}"#;
        let decoded = UiConfig::decode(bytes).unwrap();
        assert_eq!(
            decoded.file_bookmarks,
            [FileBookmark::Folder {
                name: "art".into(),
                children: vec![FileBookmark::Link {
                    name: "keep".into(),
                    target: PathBuf::from("draft.sai2"),
                }],
            }]
        );
    }

    /// A fresh folder for one test, and the settings file in it.
    fn fault_dir(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("sumi-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ui.json");
        (dir, path)
    }

    fn broken_copy(dir: &Path) -> Option<Vec<u8>> {
        std::fs::read(dir.join("ui.json.broken")).ok()
    }

    /// FA-01: one value this version does not know (a newer sumi's enum, a
    /// hand edit) used to reset every setting.
    #[test]
    fn an_unknown_value_costs_only_its_own_setting() {
        let (dir, path) = fault_dir("unknown-value");
        let bytes = br#"{"rendering":"Holographic","scale":7,"history_steps":-3,
            "move_distance":900,"fit_margin":"wide","language":["xx"],"canvas_presets":5,
            "show_navigator":false,"mcp_enabled":true,"recent":["C:/a.sai2"]}"#;
        std::fs::write(&path, bytes).unwrap();
        let cfg = UiConfig::load(&path);
        assert!(!cfg.show_navigator && cfg.mcp_enabled);
        assert_eq!(cfg.recent, [PathBuf::from("C:/a.sai2")]);
        assert_eq!(cfg.rendering, Rendering::default());
        assert_eq!(cfg.move_distance, 16);
        cfg.save(&path).unwrap();
        assert_eq!(broken_copy(&dir).as_deref(), Some(&bytes[..]));
        assert_eq!(UiConfig::load(&path), cfg);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// FA-02: entries dropped from any list, not only from the bookmarks,
    /// are kept in a copy.
    #[test]
    fn dropped_list_entries_are_kept_in_a_copy() {
        for (i, field) in [
            r#""recent":["C:/a.sai2",7]"#,
            r#""swatch_sets":[{"name":"A","size":"Huge","cells":[[1,2,3]]}]"#,
            r#""reference_images":[{"zoom":"big"}]"#,
            r#""canvas_presets":[{"name":"","width":1,"height":1,"dpi":72}]"#,
            r#""scratch_books":[{"id":3,"name":"A"},{"id":3,"name":"B"}]"#,
        ]
        .into_iter()
        .enumerate()
        {
            let (dir, path) = fault_dir(&format!("dropped-{i}"));
            let bytes = format!("{{{field}}}");
            std::fs::write(&path, &bytes).unwrap();
            UiConfig::load(&path).save(&path).unwrap();
            assert_eq!(broken_copy(&dir), Some(bytes.into_bytes()), "{field}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// FA-03: a file that was locked while sumi started is intact when the
    /// defaults are saved, and used to be replaced by them.
    #[cfg(windows)]
    #[test]
    fn a_file_locked_at_start_is_copied_before_the_defaults_replace_it() {
        use std::os::windows::fs::OpenOptionsExt;
        let (dir, path) = fault_dir("locked");
        let bytes = br#"{"show_navigator":false,"recent":["C:/a.sai2"]}"#;
        std::fs::write(&path, bytes).unwrap();
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let cfg = UiConfig::load(&path);
        assert!(cfg.show_navigator, "nothing could be read");
        drop(lock);
        cfg.save(&path).unwrap();
        assert_eq!(broken_copy(&dir).as_deref(), Some(&bytes[..]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_byte_order_mark_is_not_damage() {
        let (dir, path) = fault_dir("bom");
        std::fs::write(&path, b"\xEF\xBB\xBF{\"show_navigator\":false}").unwrap();
        let cfg = UiConfig::load(&path);
        assert!(!cfg.show_navigator);
        cfg.save(&path).unwrap();
        assert_eq!(broken_copy(&dir), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// FA-04: numbers beyond f32 became infinite, were saved as `null`, and
    /// the next start then lost every setting; window sizes went to the
    /// window system as they were.
    #[test]
    fn enormous_numbers_are_brought_back_into_range() {
        let (dir, path) = fault_dir("numbers");
        std::fs::write(
            &path,
            br#"{"nav_layer_width":1e300,"navigator_height":-1e300,"fit_margin":1e300,
            "min_pressure":-1e300,"viewer_tree_width":1e300,"scratchpad_size":1e39,
            "float_rects":[[0,0,1e30,1e30],[1e300,5,200,300],[-50,20,300,400],[5,5,-9,-9]],
            "reference_images":[{"path":"a.png","size":[1e30,300],"position":[1e30,0]}],
            "show_layers":false}"#,
        )
        .unwrap();
        let cfg = UiConfig::load(&path);
        assert!(!cfg.show_layers);
        for v in [
            cfg.nav_layer_width,
            cfg.navigator_height,
            cfg.fit_margin,
            cfg.min_pressure,
            cfg.viewer_tree_width,
            cfg.scratchpad_size,
        ] {
            assert!((0.0..=10_000.0).contains(&v), "{v}");
        }
        assert_eq!(cfg.float_rects[0], [0.0; 4]);
        assert_eq!(cfg.float_rects[1], [0.0; 4]);
        assert_eq!(cfg.float_rects[2], [-50., 20., 300., 400.]);
        assert_eq!(cfg.float_rects[3], [0.0; 4]);
        assert_eq!(cfg.reference_images[0].size, [480., 360.]);
        assert_eq!(cfg.reference_images[0].position, None);
        cfg.save(&path).unwrap();
        assert_eq!(UiConfig::load(&path), cfg);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// FA-05: settings the next start would refuse must not reach the file:
    /// it would start with the defaults and could never save again.
    #[test]
    fn settings_over_the_limits_are_not_written() {
        let (dir, path) = fault_dir("over-limit");
        UiConfig::default().save(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        let cfg = UiConfig {
            swatch_groups: vec!["g".into(); 257],
            ..Default::default()
        };
        assert!(cfg.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Whatever stands in the file, loading returns settings that can be
    /// saved and read back.
    #[test]
    fn any_damage_leaves_usable_settings() {
        let full = serde_json::to_vec(&UiConfig::default()).unwrap();
        let (dir, path) = fault_dir("any");
        let mut cases: Vec<Vec<u8>> = [
            &b""[..],
            b"null",
            b"[]",
            b"7",
            b"{",
            b"{}{}",
            b"\xFF\xFE{\0}\0",
            b"{\"recent\":[\"\xC3\x28\"]}",
            b"\0\0\0\0\0\0\0\0",
        ]
        .map(<[u8]>::to_vec)
        .into();
        cases.extend((0..full.len()).step_by(97).map(|n| full[..n].to_vec()));
        // every setting in turn as each kind of wrong value
        let fields: Vec<String> = serde_json::from_slice::<serde_json::Value>(&full)
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        for field in &fields {
            for wrong in [
                "null", "true", "-1", "1e300", "\"?\"", "[]", "[[null]]", "{}",
            ] {
                cases.push(format!("{{\"{field}\":{wrong}}}").into_bytes());
            }
        }
        for bytes in cases {
            std::fs::write(&path, &bytes).unwrap();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let cfg = UiConfig::load(&path);
            assert!(cfg.within_limits(), "{text}");
            assert!(cfg.save(&path).is_ok(), "{text}");
            assert_eq!(UiConfig::load(&path), cfg, "{text}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
