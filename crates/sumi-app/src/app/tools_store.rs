//! Tool settings kept between runs, and custom tools (SAI's 复制 of a tool
//! into an empty cell of the tool grid, with its own name and settings).
//! Saved in `tools.json` next to the interface settings (SAI keeps them in
//! `.saitdat` files).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::DragSlot;
use sumi_core::presets::BuiltinPreset;
use sumi_core::resample::Mode;
use sumi_core::stabilizer::{Level, StabilizerMode};
use sumi_core::{BrushParams, ToolKind};

use super::App;
use super::dialogs::ToolQuestion;
use crate::i18n::{tr, trf};
use crate::settings_file::{self, Repair};
use crate::ui::config::UiConfig;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToolRole {
    SelectionPen { eraser: bool },
    Bucket(sumi_core::saitool::BucketSettings),
    Gradient(sumi_core::saitool::GradientSettings),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClickZoom {
    None,
    #[default]
    In,
    Out,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DragZoom {
    None,
    #[default]
    Box,
    Scrub,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LassoMode {
    Freehand,
    Polygon,
    #[default]
    Hybrid,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolGestures {
    pub drag_sample: Mode,
    pub preview_sample: Mode,
    pub keep_line_width: bool,
    pub zoom_click: ClickZoom,
    pub zoom_drag: DragZoom,
    pub box_in: bool,
    pub box_out: bool,
    pub scrub_anchor: bool,
    pub scrub_vertical: bool,
    pub ctrl_pick: bool,
    pub pick_plain: bool,
    pub cut_plain: bool,
    pub marquee_pick: bool,
    pub marquee_cut: bool,
    pub lasso_mode: LassoMode,
    pub lasso_aa: bool,
    pub picker_drag: bool,
}

impl Default for ToolGestures {
    fn default() -> Self {
        Self {
            drag_sample: Mode::Bilinear,
            preview_sample: Mode::Bicubic,
            keep_line_width: false,
            zoom_click: ClickZoom::In,
            zoom_drag: DragZoom::Box,
            box_in: true,
            box_out: false,
            scrub_anchor: true,
            scrub_vertical: false,
            ctrl_pick: false,
            pick_plain: false,
            cut_plain: true,
            marquee_pick: false,
            marquee_cut: false,
            lasso_mode: LassoMode::Hybrid,
            lasso_aa: true,
            picker_drag: true,
        }
    }
}

/// Which layer type's tool grid a custom tool lives in: SAI's three
/// 自定义工具 asset types (Astype_ToolNrm / ToolInk / ToolShp: 普通图层,
/// 钢笔图层, 形状图层), its tool categories 1, 2 and 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolCategory {
    Raster,
    Pen,
    Shape,
}

/// A tool copied into an empty cell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomTool {
    /// Shown in the cell (SAI: up to 8 half-width / 4 full-width chars).
    pub name: String,
    /// Stable across renames, tab deletion and moving cells.
    #[serde(default)]
    pub uid: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<u64>,
    /// Index in Level::all(); None inherits the global quick-bar setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smoothing: Option<usize>,
    /// 其他: the second line under the name.
    #[serde(default)]
    pub note: String,
    pub params: BrushParams,
    /// Tool set (tab) and cell index in that set's grid.
    pub set: usize,
    pub cell: usize,
    /// A custom 钢笔图层 tool (SAI's 自定义工具 - 钢笔图层): which pen tool
    /// and group; `set` is then the pen tab (0 基本, 1 二值, 2 Ver.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pen: Option<super::pen::PenKind>,
    /// A custom 形状图层 tool (SAI's 自定义工具 - 形状图层): `pen` names the
    /// shape tool (自由线 / 创建路径 / 编辑路径 / 改颜色, basic mode) and
    /// `set` is 0, the shape layer's only group (基本).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shape: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<ToolRole>,
    /// 记录工具的当前设置: the settings kept for 还原.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded: Option<BrushParams>,
}

/// Settings kept with 记录工具的当前设置 for the tools that are not custom
/// tools (those keep theirs in [`CustomTool::recorded`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recorded {
    /// The built-in brushes', told apart by their tool kind.
    pub brushes: Vec<BrushParams>,
    /// 选区笔, 选区擦.
    pub sel: [Option<BrushParams>; 2],
    /// The pen layer's line, 修正液 and 修改线 settings.
    pub pen: [Option<BrushParams>; 3],
}

impl Recorded {
    fn valid(&self) -> bool {
        self.brushes.len() <= 64
            && self
                .brushes
                .iter()
                .chain(self.sel.iter().flatten())
                .chain(self.pen.iter().flatten())
                .all(|b| b.validate().is_ok())
    }
}

/// Which settings the tool panel is showing (see [`App::brush`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolSlot {
    Custom(u64),
    SelPen(bool),
    Pen(usize),
    Brush(ToolKind),
}

/// Session-only backup for one tool. The applied value lets controls which
/// edit BrushParams directly invalidate the backup only on a real change.
#[derive(Clone, Debug)]
pub struct Recall {
    pub before: BrushParams,
    pub after: BrushParams,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsFile {
    /// Old settings have no revision. Only upgrade an unedited factory
    /// brush once, even if someone later recreates the old parameters.
    brush_revision: u8,
    /// The built-in brushes' settings (in `ToolKind::ALL` order).
    pub brushes: Vec<BrushParams>,
    pub custom: Vec<CustomTool>,
    /// Index into `Level::all()`.
    pub stabilizer: usize,
    /// Freehand linework pen input preference. Other pen slots do not draw freehand.
    pub pen_curve_interpolation: bool,
    #[serde(skip_serializing_if = "StabilizerMode::is_inherited")]
    pub pen_stabilizer_mode: StabilizerMode,
    /// 大小倍率 per brush.
    pub size_mult: Vec<(ToolKind, f32)>,
    /// The tool in use: a built-in brush or a custom tool.
    pub tool: ToolKind,
    pub custom_active: Option<usize>,
    /// 选区笔 and 选区擦.
    pub sel_brushes: Vec<BrushParams>,
    pub selection_ellipse: bool,
    pub gestures: ToolGestures,
    pub wand: crate::selecting::WandSettings,
    pub bucket: crate::selecting::WandSettings,
    /// Tool sets after SAI's four (imported SAI tool groups), by name.
    pub extra_sets: Vec<String>,
    pub recorded: Recorded,
    /// The pen layer's basic line, eraser and weight tools, known by their
    /// position. Files from before they were saved have none.
    pub pen_brushes: Vec<Option<BrushParams>>,
    pub gradient: sumi_core::saitool::GradientSettings,
}

impl ToolsFile {
    const BRUSH_REVISION: u8 = 1;
    /// A file with more than this is refused as a whole when it is read, so
    /// nothing may be added beyond it: no tool would be saved any more.
    pub(super) const MAX_TOOLS: usize = 4096;
    pub(super) const MAX_SETS: usize = 256;

    /// Why `tools` custom tools in `sets` added groups cannot be kept.
    pub(super) fn over_limit(tools: usize, sets: usize) -> Option<&'static str> {
        if tools > Self::MAX_TOOLS {
            Some(tr("合并后超出 4096 个自定义工具的上限。"))
        } else if sets > Self::MAX_SETS {
            Some(tr("合并后超出 256 个自定义工具组的上限。"))
        } else {
            None
        }
    }

    pub(super) fn upgrade_factory_brushes(&mut self) {
        if self.brush_revision >= Self::BRUSH_REVISION {
            return;
        }
        for b in &mut self.brushes {
            if matches!(
                b.tool,
                ToolKind::Pencil
                    | ToolKind::Airbrush
                    | ToolKind::Brush
                    | ToolKind::Watercolor
                    | ToolKind::Marker
            ) && !self
                .recorded
                .brushes
                .iter()
                .any(|saved| saved.tool == b.tool)
                && (*b == b.tool.previous_basic_preset() || *b == early_basic(b.tool))
            {
                *b = b.tool.basic_preset();
            }
        }
        for c in &mut self.custom {
            if c.set == 3
                && c.link.is_none()
                && c.recorded.is_none()
                && c.smoothing.is_none()
                && c.note.is_empty()
                && c.role.is_none()
                && let Some(p) = sumi_core::presets::builtin_preset(c.set, c.cell)
                && c.uid == CustomTool::legacy_uid(c.set, c.cell, false)
                && c.factory_name() == Some(p.name)
                && c.params == p.previous_params()
            {
                c.params = p.params();
            }
        }
        self.brush_revision = Self::BRUSH_REVISION;
    }

    fn within_limits(&self) -> bool {
        self.brushes.len() <= 64
            && self.custom.len() <= Self::MAX_TOOLS
            && self.size_mult.len() <= 64
            && self.sel_brushes.len() <= 2
            && self.pen_brushes.len() <= 64
            && self.extra_sets.len() <= Self::MAX_SETS
            && self.custom.iter().all(|c| c.cell < 4096 && c.set < 260)
    }

    pub fn path() -> PathBuf {
        UiConfig::path().with_file_name("tools.json")
    }

    /// The saved tools, without the entries that cannot be read or used.
    /// `None` when there is no file, it is not JSON, or it is over the
    /// limits: the program then starts with the factory tools. Whenever
    /// something was left out the file is marked, so that the first save
    /// keeps a copy of it.
    pub fn load(path: &Path) -> Option<ToolsFile> {
        let bytes = settings_file::read(path).ok()??;
        let mut repair = Repair::new(Some("tools.json"));
        let file = Self::decode(settings_file::json_text(&bytes), &mut repair);
        // `App::restore_tools` leaves these out without a word.
        let unusable = file.as_ref().is_some_and(|f| {
            let sets = 4 + f.extra_sets.len();
            !f.custom.iter().all(|c| c.usable(sets))
                || !f.recorded.valid()
                || f.brushes
                    .iter()
                    .chain(&f.sel_brushes)
                    .chain(f.pen_brushes.iter().flatten())
                    .any(|b| b.validate().is_err())
        });
        if file.is_none() || repair.dropped || unusable {
            settings_file::mark_partly_read(path);
        }
        file.filter(Self::within_limits)
    }

    fn decode(bytes: &[u8], repair: &mut Repair) -> Option<Self> {
        if let Ok(file) = serde_json::from_slice(bytes) {
            return Some(file);
        }
        let mut json: serde_json::Value = match serde_json::from_slice(bytes) {
            Ok(json) => json,
            Err(error) => {
                repair.note(format_args!("(whole file)"), &error);
                return None;
            }
        };
        if !json.is_object() {
            repair.note(format_args!("(whole file)"), &"not an object");
            return None;
        }
        let gone = repair.list::<CustomTool>(&mut json, "custom");
        if let Some(active) = json.get_mut("custom_active") {
            // Not `remap_index`: a removed active tool means none, not the
            // first of the others.
            let index = active.as_u64().and_then(|i| usize::try_from(i).ok());
            *active = match index.map(|i| (i, gone.binary_search(&i))) {
                Some((i, Err(before))) => (i - before).into(),
                _ => serde_json::Value::Null,
            };
        }
        repair.list::<BrushParams>(&mut json, "brushes");
        repair.list::<BrushParams>(&mut json, "sel_brushes");
        repair.slots::<Option<BrushParams>>(&mut json, "pen_brushes", &serde_json::Value::Null);
        repair.list::<(ToolKind, f32)>(&mut json, "size_mult");
        // A tool names its set by position: keep a nameless set's place.
        repair.slots::<String>(&mut json, "extra_sets", &"?".into());
        if let Some(recorded) = json.get_mut("recorded") {
            repair.list::<BrushParams>(recorded, "brushes");
            for field in ["sel", "pen"] {
                repair.slots::<Option<BrushParams>>(recorded, field, &serde_json::Value::Null);
            }
        }
        repair.fields::<Self>(&mut json);
        serde_json::from_value(json).ok()
    }

    pub(super) fn save_if_changed(self, saved: &mut Self, path: &Path) -> std::io::Result<()> {
        if self != *saved {
            self.save(path)?;
            *saved = self;
        }
        Ok(())
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let over_limits = || std::io::Error::other(tr("工具集合超过数量限制，未覆盖原文件"));
        // The next start would refuse such a file as a whole.
        if !self.within_limits() {
            return Err(over_limits());
        }
        if path.exists() {
            let bytes = sumi_core::io::read_small_file(path).map_err(|_| {
                std::io::Error::other(tr("工具设置无法读取或超过 16 MiB，未覆盖原文件"))
            })?;
            let mut repair = Repair::new(None);
            match Self::decode(settings_file::json_text(&bytes), &mut repair) {
                Some(c) if !c.within_limits() => return Err(over_limits()),
                Some(_) if !repair.dropped => {}
                _ => settings_file::mark_partly_read(path),
            }
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        settings_file::replace(path, &json)
    }
}

/// Each saved pen brush goes back to its own slot. One that is missing or
/// cannot be used leaves that slot's factory settings.
fn take_pen_brushes(brushes: &mut [BrushParams], saved: &[Option<BrushParams>]) {
    for (brush, saved) in brushes.iter_mut().zip(saved) {
        if let Some(saved) = saved
            && saved.tool == brush.tool
            && saved.validate().is_ok()
        {
            brush.clone_from(saved);
        }
    }
}

/// When to write the tool settings again after it failed. The check for
/// changes runs every frame; without a pause a folder that cannot be written
/// to (read-only, full, held by a sync client) would be tried on every one of
/// them, each time with a flush to the disk, and the message would cover the
/// status line for good.
#[derive(Default)]
pub(super) struct SaveRetry {
    after: Option<Instant>,
    /// The error already shown.
    shown: String,
}

impl SaveRetry {
    pub(super) const PAUSE: Duration = Duration::from_secs(30);

    fn due(&self, now: Instant) -> bool {
        self.after.is_none_or(|after| now >= after)
    }

    /// Whether to show `error`: each one once, until a save works again.
    fn failed(&mut self, now: Instant, error: &str) -> bool {
        self.after = Some(now + Self::PAUSE);
        let new = self.shown != error;
        if new {
            self.shown = error.to_owned();
        }
        new
    }
}

// The first eight-tool editor predates BrushDetails. Match the full set of
// parameters rather than identifying an old default by name or diameter.
fn early_basic(tool: ToolKind) -> BrushParams {
    let mut b = tool.preset();
    b.sharpness = 0.0;
    b.blend_by_pressure = true;
    b.blur_pressure = if tool == ToolKind::Marker { 0.0 } else { 0.5 };
    b.min_size = 0.5;
    b.blending = if tool == ToolKind::Watercolor {
        0.3
    } else {
        0.0
    };
    b.persistence = 0.5;
    if tool == ToolKind::Pencil {
        b.size = 10.0;
        b.min_size = 0.0;
    }
    b
}

impl CustomTool {
    /// The factory preset this tool is. Told by the uid, not by the cell:
    /// tools can change places in the tool manager.
    pub(super) fn factory_preset(&self) -> Option<&'static BuiltinPreset> {
        if self.category() != ToolCategory::Raster {
            return None;
        }
        sumi_core::presets::BUILTIN_PRESETS
            .iter()
            .find(|p| self.uid == Self::legacy_uid(p.set, p.cell, false))
    }

    fn factory_name(&self) -> Option<&'static str> {
        self.factory_preset()
            .filter(|p| self.name == p.name)
            .map(|p| p.name)
    }

    /// The settings the tool had when it was new.
    pub(super) fn initial_params(&self) -> BrushParams {
        match (self.pen, self.factory_preset()) {
            (Some(p), _) => super::pen::PenState::default().brushes[p.tool.slot()].clone(),
            (None, Some(preset)) => preset.params(),
            (None, None) => self.params.tool.basic_preset(),
        }
    }

    pub(super) fn display_name(&self) -> &str {
        self.factory_name().map_or(self.name.as_str(), tr)
    }

    pub(super) fn kind_name(&self) -> &'static str {
        use super::pen::{PenMode, PenTool};
        if let Some(pen) = self.pen {
            if self.shape
                && let Some((_, name)) =
                    Self::SHAPE_TOOLS.iter().find(|(tool, _)| *tool == pen.tool)
            {
                return tr(name);
            }
            return match (pen.tool, pen.mode) {
                (PenTool::Pen, PenMode::Binary) => tr("二值描线笔"),
                (PenTool::Eraser, PenMode::Binary) => tr("二值修正液"),
                (PenTool::Curve, PenMode::Binary) => tr("二值曲线"),
                (PenTool::Polyline, PenMode::Binary) => tr("二值折线"),
                (PenTool::Pen, _) => tr("钢笔"),
                (PenTool::Eraser, _) => tr("修正液"),
                (PenTool::Weight, _) => tr("修改线"),
                (PenTool::Recolor, _) => tr("改颜色"),
                (PenTool::Edit, _) => tr("编辑路径"),
                (PenTool::Pressure, _) => tr("笔压"),
                (PenTool::Curve, _) => tr("曲线"),
                (PenTool::Polyline, _) => tr("折线"),
            };
        }
        match self.role {
            Some(ToolRole::SelectionPen { eraser: false }) => tr("选区笔"),
            Some(ToolRole::SelectionPen { eraser: true }) => tr("选区擦"),
            Some(ToolRole::Bucket(_)) => tr("油漆桶"),
            Some(ToolRole::Gradient(_)) => tr("渐变"),
            None => super::labels::tool_name(self.params.tool),
        }
    }

    pub fn category(&self) -> ToolCategory {
        match (self.shape, self.pen) {
            (true, _) => ToolCategory::Shape,
            (false, Some(_)) => ToolCategory::Pen,
            (false, None) => ToolCategory::Raster,
        }
    }

    fn usable_on(&self, grid: ToolCategory, pen_tab: usize, selection: Option<bool>) -> bool {
        if self.category() == grid {
            return true;
        }
        // The built-in Ver.1 pen-panel selection cells share raster factory presets.
        grid == ToolCategory::Pen
            && pen_tab == 2
            && self.category() == ToolCategory::Raster
            && selection.is_some_and(|eraser| {
                self.uid == Self::factory_selection_uid(eraser)
                    && self.role == Some(ToolRole::SelectionPen { eraser })
            })
    }

    /// The tools a shape layer can hold, with SAI's names (shown and used
    /// as new tools' names through `tr`) (Tool_ShapePen,
    /// Tool_PathPlot, Tool_PathEdit, Tool_ShapeCol). SAI 2 (2024) returns -1
    /// when asked to create 更改形状 (shapechg, type 46).
    pub const SHAPE_TOOLS: [(super::pen::PenTool, &'static str); 4] = [
        (super::pen::PenTool::Pen, "自由线"),     // i18n: key
        (super::pen::PenTool::Curve, "创建路径"), // i18n: key
        (super::pen::PenTool::Edit, "编辑路径"),  // i18n: key
        (super::pen::PenTool::Recolor, "改颜色"), // i18n: key
    ];

    /// Whether the tool can be shown and drawn with, given the number of tool
    /// sets there are. [`ToolsFile::load`] and [`App::restore_tools`] must
    /// agree on this: what one drops silently the other has to report.
    fn usable(&self, sets: usize) -> bool {
        self.params.validate().is_ok()
            && (self.pen.is_some() || self.set < sets)
            && (!self.shape || self.valid_shape())
    }

    fn valid_shape(&self) -> bool {
        self.pen.is_some_and(|p| {
            p.mode == super::pen::PenMode::Basic
                && Self::SHAPE_TOOLS.iter().any(|(t, _)| *t == p.tool)
        })
    }

    pub fn action_id(&self) -> String {
        format!("Tool_cell_{}", self.uid)
    }
    pub(super) fn factory_selection_uid(eraser: bool) -> u64 {
        Self::legacy_uid(2, 6 + usize::from(eraser), false)
    }

    fn legacy_uid(set: usize, cell: usize, pen: bool) -> u64 {
        1 + cell as u64 + ((set as u64) << 12) + ((pen as u64) << 24)
    }
}

impl App {
    pub(super) fn custom_index(&self, uid: u64) -> Option<usize> {
        self.custom_tools.iter().position(|c| c.uid == uid)
    }

    /// The grid the tool panel shows for the active layer.
    pub(crate) fn grid_category(&self) -> ToolCategory {
        if self.shape_layer() {
            ToolCategory::Shape
        } else if self.pen_layer().is_some() {
            ToolCategory::Pen
        } else {
            ToolCategory::Raster
        }
    }

    pub(super) fn active_uid(&self) -> Option<u64> {
        self.tool
            .custom()
            .and_then(|i| self.custom_tools.get(i))
            .map(|c| c.uid)
    }

    pub(super) fn next_custom_uid(&self) -> u64 {
        // Include saved bindings for deleted cells so reusing a grid location
        // never silently transfers a shortcut.
        let used: std::collections::BTreeSet<_> = self
            .custom_tools
            .iter()
            .map(|c| c.uid)
            .chain(self.retired_tool_uids.iter().copied())
            .chain(
                self.keymap
                    .bindings
                    .keys()
                    .filter_map(|id| crate::keymap::custom_uid(id)),
            )
            .collect();
        (1u64 << 32..).find(|uid| !used.contains(uid)).unwrap()
    }

    pub(super) fn source_index(&self, i: usize) -> usize {
        self.custom_tools
            .get(i)
            .and_then(|cell| {
                let uid = cell.link?;
                self.custom_tools.iter().position(|c| {
                    c.uid == uid && c.link.is_none() && c.category() == cell.category()
                })
            })
            .unwrap_or(i)
    }

    pub(super) fn active_source(&self) -> Option<usize> {
        let i = self.tool.custom()?;
        self.custom_tools
            .get(i)?
            .usable_on(
                self.grid_category(),
                self.pen.tab,
                self.tool.selection_pen(),
            )
            .then(|| self.source_index(i))
    }
    pub(crate) fn effective_stabilizer(&self) -> Level {
        self.active_source()
            .and_then(|i| self.custom_tools.get(i))
            .and_then(|c| c.smoothing)
            .and_then(|n| Level::all().get(n).copied())
            .unwrap_or(self.stabilizer)
    }

    pub(crate) fn ver1_stabilizer_enabled(&self) -> bool {
        self.brush()
            .details
            .stabilizer_mode
            .is_ver1(self.ui_cfg.ver1_stroke_taper)
    }

    /// Add factory cells missing from older tools.json files without replacing edits.
    pub fn ensure_builtin_presets(&mut self) {
        for p in sumi_core::presets::BUILTIN_PRESETS {
            let uid = CustomTool::legacy_uid(p.set, p.cell, false);
            if self.custom_index(uid).is_some()
                || self
                    .custom_tools
                    .iter()
                    .any(|c| c.pen.is_none() && c.set == p.set && c.cell == p.cell)
            {
                continue;
            }
            self.custom_tools.push(CustomTool {
                name: p.name.into(),
                uid,
                link: None,
                smoothing: None,
                note: String::new(),
                params: p.params(),
                set: p.set,
                cell: p.cell,
                pen: None,
                shape: false,
                role: match (p.set, p.cell) {
                    (2, 6 | 7) => Some(ToolRole::SelectionPen {
                        eraser: p.cell == 7,
                    }),
                    _ => None,
                },
                recorded: None,
            });
        }
    }

    /// Select the independent settings belonging to a factory preset cell.
    pub fn select_builtin_preset(&mut self, set: usize, cell: usize) {
        if sumi_core::presets::builtin_preset(set, cell).is_none() {
            return;
        }
        self.ensure_builtin_presets();
        if let Some(i) = self
            .custom_tools
            .iter()
            .position(|c| c.pen.is_none() && c.set == set && c.cell == cell)
        {
            self.tool_ui.set = set;
            self.select_custom(i);
        }
    }

    fn stabilizer_index(level: Level) -> usize {
        // The order is part of tools.json. Use the same list for comparison
        // and persistence without allocating it on every idle frame.
        static LEVELS: std::sync::LazyLock<Vec<Level>> = std::sync::LazyLock::new(Level::all);
        LEVELS.iter().position(|&l| l == level).unwrap_or(3)
    }

    /// The current tool settings as they would be saved.
    pub fn tools_snapshot(&self) -> ToolsFile {
        let pen = &self.pen.brushes[super::pen::PenTool::Pen.slot()].details;
        let mut mult: Vec<(ToolKind, f32)> = self.tool_ui_mults();
        mult.sort_by_key(|(k, _)| ToolKind::ALL.iter().position(|t| t == k));
        ToolsFile {
            brush_revision: ToolsFile::BRUSH_REVISION,
            pen_curve_interpolation: pen.curve_interpolation,
            pen_stabilizer_mode: pen.stabilizer_mode,
            brushes: self.brushes.clone(),
            custom: self.custom_tools.clone(),
            stabilizer: Self::stabilizer_index(self.stabilizer),
            size_mult: mult,
            tool: self.tool.brush(),
            custom_active: self.tool.custom(),
            sel_brushes: self.sel_brushes.to_vec(),
            selection_ellipse: self.selection_ellipse,
            gestures: self.tool_gestures,
            wand: self.wand,
            bucket: self.basic_bucket.basic(self.bucket),
            extra_sets: self.extra_sets.clone(),
            recorded: self.recorded.clone(),
            pen_brushes: self.pen.brushes.iter().cloned().map(Some).collect(),
            gradient: self.basic_gradient.basic(self.gradient),
        }
    }

    /// Take over saved tool settings (at start-up).
    pub fn restore_tools(&mut self, mut f: ToolsFile) {
        take_pen_brushes(&mut self.pen.brushes, &f.pen_brushes);
        // Versions that do not save the pen brushes keep these two apart.
        let pen = &mut self.pen.brushes[super::pen::PenTool::Pen.slot()].details;
        pen.curve_interpolation = f.pen_curve_interpolation;
        pen.stabilizer_mode = f.pen_stabilizer_mode;
        let levels = Level::all();
        // Filter first so an unusable entry cannot take a surviving tool's ID.
        let sets = 4 + f.extra_sets.len();
        let mut active = None;
        let mut valid = Vec::with_capacity(f.custom.len());
        for (original, mut cell) in f.custom.drain(..).enumerate() {
            if !cell.usable(sets) {
                continue;
            }
            if cell.shape {
                cell.set = 0;
            }
            if f.custom_active == Some(original) {
                active = Some(valid.len());
            }
            cell.recorded = cell.recorded.filter(|r| r.validate().is_ok());
            valid.push(cell);
        }
        f.custom = valid;
        let explicit: std::collections::HashSet<_> = f.custom.iter().map(|c| c.uid).collect();
        let reserved: std::collections::HashSet<_> = f
            .custom
            .iter()
            .flat_map(|c| [Some(c.uid), c.link])
            .flatten()
            .chain(self.retired_tool_uids.iter().copied())
            .chain(
                self.keymap
                    .bindings
                    .keys()
                    .filter_map(|s| crate::keymap::custom_uid(s)),
            )
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut fresh = 1u64 << 32;
        let mut duplicates = std::collections::HashSet::new();
        let mut migrated = false;
        for c in &mut f.custom {
            c.smoothing = c.smoothing.filter(|i| *i < levels.len());
            if c.uid == 0 {
                migrated = true;
                let legacy = CustomTool::legacy_uid(c.set, c.cell, c.pen.is_some());
                if !explicit.contains(&legacy) {
                    c.uid = legacy;
                }
            }
            if c.uid == 0 || !seen.insert(c.uid) {
                migrated = true;
                if c.uid != 0 {
                    duplicates.insert(c.uid);
                }
                while reserved.contains(&fresh) || seen.contains(&fresh) {
                    fresh += 1;
                }
                c.uid = fresh;
                fresh += 1;
                seen.insert(c.uid);
            }
        }
        if f.custom
            .iter()
            .any(|c| c.link.is_some_and(|uid| duplicates.contains(&uid)))
        {
            self.status = tr("工具编号重复，旧链接保留原编号，请核对链接目标。").into();
        }
        self.selection_ellipse = f.selection_ellipse;
        self.tool_gestures = f.gestures;
        self.wand = f.wand;
        self.basic_bucket = Default::default();
        self.basic_gradient = Default::default();
        self.bucket = f.bucket;
        self.gradient = f.gradient;
        // by kind, so files from before a tool kind was added still load
        for b in f.brushes.into_iter().filter(|b| b.validate().is_ok()) {
            let i = Self::tool_index(b.tool);
            self.brushes[i] = b;
        }
        if let [pen, eraser] = f.sel_brushes.as_slice()
            && pen.validate().is_ok()
            && eraser.validate().is_ok()
            && eraser.tool == ToolKind::Eraser
        {
            self.sel_brushes = [pen.clone(), eraser.clone()];
        }
        self.extra_sets = f.extra_sets;
        if f.recorded.valid() {
            self.recorded = f.recorded;
        }
        self.recalls.clear();
        self.tool_question = None;
        self.custom_tools = f.custom;
        if let Some(l) = Level::all().get(f.stabilizer) {
            self.stabilizer = *l;
        }
        self.set_tool_ui_mults(&f.size_mult);
        self.tool.load(f.tool, active);
        self.ensure_builtin_presets();
        if let Some(i) = self.tool.custom()
            && self.custom_tools[i].pen.is_none()
        {
            self.select_custom(i);
        }
        self.tools_saved = self.tools_snapshot();
        if migrated {
            // Persist the repaired IDs before a shortcut based on one is used on restart.
            self.tools_saved.custom.clear();
        }
    }

    /// Compare the borrowed settings before copying any brush or custom
    /// asset name. Destructure exhaustively so a new persisted field must
    /// also be accounted for here. Keep normalization in sync with tools_snapshot.
    fn tools_match_saved(&self) -> bool {
        let ToolsFile {
            brush_revision,
            brushes,
            custom,
            stabilizer,
            pen_curve_interpolation,
            pen_stabilizer_mode,
            size_mult,
            tool,
            custom_active,
            sel_brushes,
            selection_ellipse,
            gestures,
            wand,
            bucket,
            extra_sets,
            recorded,
            pen_brushes,
            gradient,
        } = &self.tools_saved;
        let pen = &self.pen.brushes[super::pen::PenTool::Pen.slot()].details;
        *brush_revision == ToolsFile::BRUSH_REVISION
            && *tool == self.tool.brush()
            && *custom_active == self.tool.custom()
            && *stabilizer == Self::stabilizer_index(self.stabilizer)
            && *pen_curve_interpolation == pen.curve_interpolation
            && *pen_stabilizer_mode == pen.stabilizer_mode
            && *selection_ellipse == self.selection_ellipse
            && *gestures == self.tool_gestures
            && *wand == self.wand
            && *bucket == self.basic_bucket.basic(self.bucket)
            && *gradient == self.basic_gradient.basic(self.gradient)
            && (pen_brushes.iter().map(Option::as_ref)).eq(self.pen.brushes.iter().map(Some))
            && self.tool_ui.matches_size_mults(size_mult)
            && *brushes == self.brushes
            && sel_brushes.as_slice() == self.sel_brushes.as_slice()
            && *extra_sets == self.extra_sets
            && *recorded == self.recorded
            && *custom == self.custom_tools
    }

    /// Write the tool settings when they changed (not mid-drag).
    pub fn save_tools(&mut self, ctx: &eframe::egui::Context) {
        self.discard_edited_recalls();
        if ctx.input(|i| i.pointer.any_down())
            || self.doc.drag.stroke().is_some()
            || !self.tools_retry.due(Instant::now())
            || self.tools_match_saved()
        {
            return;
        }
        match self
            .tools_snapshot()
            .save_if_changed(&mut self.tools_saved, &self.tools_path)
        {
            Ok(()) => self.tools_retry = SaveRetry::default(),
            Err(e) => {
                let error = crate::i18n::error_text(&e);
                // the time after the attempt, which can itself take long
                if self.tools_retry.failed(Instant::now(), &error) {
                    self.status = trf("⚠ 无法保存工具设置：{error}", &[("error", &error)]);
                }
                ctx.request_repaint_after(SaveRetry::PAUSE);
            }
        }
    }

    /// Pick a custom tool.
    pub fn select_custom(&mut self, i: usize) {
        if i >= self.custom_tools.len() {
            return;
        }
        self.leave_tool();
        let cell = &self.custom_tools[i];
        self.layer_tools.chosen(cell.category());
        match cell.category() {
            // The shape layer has one group; the pen layer's tab stays.
            ToolCategory::Shape => {}
            ToolCategory::Pen => self.pen.tab = cell.set,
            ToolCategory::Raster => self.tool_ui.set = cell.set,
        }
        if let Some(c) = self.custom_tools.get(self.source_index(i)) {
            if let Some(k) = c.pen {
                self.select_pen_tool(k.tool, k.mode);
                self.tool.set_custom(Some(i));
                return;
            }
            let selection_pen = match c.role {
                Some(ToolRole::SelectionPen { eraser }) => Some(eraser),
                _ => None,
            };
            self.tool.pick_custom(i, c.params.tool, selection_pen);
            match c.role {
                Some(ToolRole::SelectionPen { .. }) | None => {}
                Some(ToolRole::Bucket(_)) => self.tool.pick_canvas(super::CanvasTool::Bucket),
                Some(ToolRole::Gradient(_)) => self.tool.pick_canvas(super::CanvasTool::Gradient),
            }
            self.lend_fill_settings(i);
            // pick_canvas cleared it for the bucket and gradient roles
            self.tool.set_custom(Some(i));
        }
    }

    /// Linked tool cells share the same settings, as in SAI 2.
    pub fn duplicate_custom_cell(&mut self, index: usize, set: usize, used: &[usize], link: bool) {
        // A copy is the user's own tool and is not translated any more, so it
        // starts with the name shown on the cell it was made from.
        let shown = &self.custom_tools[index];
        let (name, note) = (shown.display_name().to_owned(), shown.note.clone());
        let source = self.custom_tools[self.source_index(index)].clone();
        let cell = self.free_custom_cell(set, used, source.category());
        self.new_custom_tool(source.params, &name, set, cell, source.pen, source.shape);
        let i = self.custom_tools.len() - 1;
        let cell = &mut self.custom_tools[i];
        cell.name = name;
        cell.note = note;
        cell.role = source.role;
        cell.smoothing = source.smoothing;
        cell.link = link.then_some(source.uid);
        cell.recorded = source.recorded;
        self.select_custom(i);
    }

    /// The first cell of `set` in `category`'s grid that neither a factory
    /// cell (`used`) nor a custom tool occupies.
    fn free_custom_cell(&self, set: usize, used: &[usize], category: ToolCategory) -> usize {
        let taken: Vec<usize> = self
            .custom_tools
            .iter()
            .filter(|c| c.set == set && c.category() == category)
            .map(|c| c.cell)
            .collect();
        (0..10_000)
            .find(|c| !used.contains(c) && !taken.contains(c))
            .unwrap_or(0)
    }

    /// 复制: copy a tool's settings into the first free cell of a set. A
    /// line tool copied while a shape layer is active is a shape tool.
    pub fn copy_tool(
        &mut self,
        params: BrushParams,
        name: &str,
        set: usize,
        used: &[usize],
        pen: Option<super::pen::PenKind>,
    ) {
        let shape = pen.is_some() && self.shape_layer();
        let category = match (shape, pen) {
            (true, _) => ToolCategory::Shape,
            (false, Some(_)) => ToolCategory::Pen,
            (false, None) => ToolCategory::Raster,
        };
        let cell = self.free_custom_cell(set, used, category);
        self.new_custom_tool(params, name, set, cell, pen, shape);
    }

    /// Add and select a custom tool at a given cell (新建工具 / 复制).
    pub fn new_custom_tool(
        &mut self,
        params: BrushParams,
        name: &str,
        set: usize,
        cell: usize,
        pen: Option<super::pen::PenKind>,
        shape: bool,
    ) {
        let name = super::dialogs::fit_tool_name(name);
        self.custom_tools.push(CustomTool {
            uid: self.next_custom_uid(),
            link: None,
            smoothing: None,
            name,
            note: String::new(),
            params,
            set: if shape { 0 } else { set },
            cell,
            pen,
            shape,
            role: None,
            recorded: None,
        });
        self.select_custom(self.custom_tools.len() - 1);
    }

    /// 删除 a custom tool.
    pub fn delete_custom(&mut self, i: usize) {
        if i >= self.custom_tools.len() {
            return;
        }
        let c = &self.custom_tools[i];
        if c.factory_preset().is_some() {
            return;
        }
        let removed = c.clone();
        // SAI keeps a shared tool alive until its last reference disappears.
        // Sumi promotes a surviving cell to keep the shared settings addressable.
        let mut successor = None;
        for alias in self
            .custom_tools
            .iter_mut()
            .filter(|c| c.link == Some(removed.uid))
        {
            alias.link = successor;
            if successor.is_some() {
                continue;
            }
            successor = Some(alias.uid);
            alias.params = removed.params.clone();
            alias.role = removed.role;
            alias.smoothing = removed.smoothing;
            alias.recorded.clone_from(&removed.recorded);
        }
        self.retired_tool_uids.insert(removed.uid);
        self.custom_tools.remove(i);
        if let Some(backup) = self.recalls.remove(&ToolSlot::Custom(removed.uid))
            && let Some(uid) = successor
        {
            self.recalls.insert(ToolSlot::Custom(uid), backup);
        }
        if self.tool_question == Some(ToolQuestion::Record(ToolSlot::Custom(removed.uid))) {
            self.tool_question = successor.map(|uid| ToolQuestion::Record(ToolSlot::Custom(uid)));
        }
        self.tool.custom_removed(i);
        if self.tool.custom().is_none() {
            // A deleted bucket leaves the basic bucket in the hand.
            self.give_back_fill_settings();
        }
    }
}

/// SAI-0890: a custom shape-layer tool made through the grid's 新建工具
/// route, selected, edited, saved to tools.json, reloaded and deleted.
/// Call with a shape layer active.
impl App {
    pub fn selftest_shape_tools(&mut self) {
        use super::pen::{PenKind, PenMode, PenState, PenTool};
        use crate::selftest::check;
        let before = self.custom_tools.len();
        let cell = 12;
        self.new_custom_tool(
            PenState::default().brushes[PenTool::Curve.slot()].clone(),
            "创建路径", // i18n: keep (self-test data)
            0,
            cell,
            Some(PenKind {
                tool: PenTool::Curve,
                mode: PenMode::Basic,
            }),
            true,
        );
        let i = self.custom_tools.len() - 1;
        let uid = self.custom_tools[i].uid;
        self.brush_mut().size = 7.0;
        let c = &self.custom_tools[i];
        check(
            "new shape tool fills the empty cell and is selected",
            self.custom_tools.len() == before + 1
                && self.grid_category() == ToolCategory::Shape
                && c.category() == ToolCategory::Shape
                && (c.set, c.cell) == (0, cell)
                && self.tool.custom() == Some(i)
                && self.pen_active()
                && self.path_tool() == PenTool::Curve
                && c.params.size == 7.0,
            format!("{c:?}"),
        );
        let path = self.tools_path.with_file_name("shape-tools-roundtrip.json");
        let snapshot = self.tools_snapshot();
        if let Some(loaded) = snapshot
            .save(&path)
            .ok()
            .and_then(|()| ToolsFile::load(&path))
        {
            self.restore_tools(loaded);
        }
        let kept = self.custom_index(uid).map(|k| self.custom_tools[k].clone());
        check(
            "shape tool survives tools.json save and reload",
            kept.as_ref().is_some_and(|c| {
                c.shape && c.cell == cell && c.name == "创建路径" && c.params.size == 7.0 // i18n: keep
            }),
            format!("{kept:?}"),
        );
        if let Some(k) = self.custom_index(uid) {
            self.delete_custom(k);
        }
        check(
            "deleting the shape tool removes it",
            self.custom_index(uid).is_none() && self.custom_tools.len() == before,
            self.custom_tools.len(),
        );
        let _ = std::fs::remove_file(path);
    }
}

/// Exercise the same selection route used by the preset cells, then reload tools.json.
impl App {
    pub fn selftest_factory_presets(&mut self) {
        let app = self;
        use crate::app::tools_store::ToolsFile;
        use crate::selftest::check;
        use sumi_core::brush::ShapeKind;
        let original = app.tools_snapshot();
        let old_set = app.tool_ui.set;
        let base = app.brushes.clone();
        app.select_builtin_preset(3, 5);
        let oil = app.brush().clone();
        check(
            "art oil selects a mixing bristle brush",
            app.tool_ui.set == 3
                && app.tool.custom().is_some()
                && oil.mix().is_some()
                && oil
                    .shape
                    .as_ref()
                    .is_some_and(|s| s.kind == ShapeKind::Bristle && s.name == "sumi 榛形") // i18n: keep
                && oil == sumi_core::presets::builtin_preset(3, 5).unwrap().params(),
            format!("{:?}", oil),
        );
        app.brush_mut().size = 37.0;
        app.select_builtin_preset(3, 6);
        check(
            "oil and gouache settings are independent",
            app.brush().size == 50.0,
            app.brush().size,
        );
        app.select_builtin_preset(2, 2);
        check(
            "Ver.1 brush has its own pressure and mixing settings",
            app.brush().ver1_density
                && app.brush().amplify == 1.0
                && app.brush().persistence == 0.8,
            app.brush().persistence,
        );
        app.brush_mut().size = 23.0;
        app.select_builtin_preset(3, 5);
        let snapshot = app.tools_snapshot();
        let path = app.tools_path.with_file_name("factory-roundtrip.json");
        let loaded = snapshot
            .save(&path)
            .ok()
            .and_then(|()| ToolsFile::load(&path));
        check(
            "factory settings save and load",
            loaded.as_ref() == Some(&snapshot),
            path.display(),
        );
        if let Some(loaded) = loaded {
            app.restore_tools(loaded);
            check(
                "restored oil selection retains edits",
                app.tool_ui.set == 3 && app.brush().size == 37.0,
                app.brush().size,
            );
            app.select_builtin_preset(2, 2);
            check(
                "restored Ver.1 retains independent edits",
                app.brush().size == 23.0,
                app.brush().size,
            );
        }
        check(
            "preset edits leave basic brushes unchanged",
            app.brushes == base,
            "basic tool settings",
        );
        app.restore_tools(ToolsFile::default());
        check(
            "old tools files gain all factory cells",
            sumi_core::presets::BUILTIN_PRESETS.iter().all(|p| {
                app.custom_tools
                    .iter()
                    .filter(|c| c.pen.is_none() && c.set == p.set && c.cell == p.cell)
                    .count()
                    == 1
            }),
            app.custom_tools.len(),
        );
        app.ensure_builtin_presets();
        check(
            "factory migration is idempotent",
            app.custom_tools.len() == sumi_core::presets::BUILTIN_PRESETS.len(),
            app.custom_tools.len(),
        );
        let selection = app.sel_brushes.clone();
        app.select_builtin_preset(2, 6);
        app.brush_mut().size = 19.0;
        app.select_builtin_preset(2, 7);
        check(
            "Ver.1 selection pens keep independent settings",
            app.brush().size == 50.0 && app.sel_brushes == selection,
            app.brush().size,
        );
        app.select_builtin_preset(2, 6);
        check(
            "Ver.1 selection pen retains its edit",
            app.brush().size == 19.0,
            app.brush().size,
        );
        app.set_brush_tool(ToolKind::Pencil);
        app.restore_tools(original);
        app.tool_ui.set = old_set;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_types_use_localized_raster_pen_and_shape_labels() {
        use super::super::pen::{PenKind, PenMode, PenTool};
        let mut cell: CustomTool = serde_json::from_value(serde_json::json!({
            "set": 0, "cell": 12, "name": "Personal", "params": ToolKind::Watercolor.preset()
        }))
        .unwrap();
        assert_eq!(cell.kind_name(), tr("水彩笔"));
        cell.pen = Some(PenKind {
            tool: PenTool::Curve,
            mode: PenMode::Basic,
        });
        assert_eq!(cell.kind_name(), tr("曲线"));
        cell.pen.as_mut().unwrap().mode = PenMode::Binary;
        assert_eq!(cell.kind_name(), tr("二值曲线"));
        cell.pen.as_mut().unwrap().mode = PenMode::Basic;
        cell.shape = true;
        assert_eq!(cell.kind_name(), tr("创建路径"));
        assert_eq!(cell.display_name(), "Personal");
    }

    #[test]
    fn only_unchanged_original_brushes_upgrade() {
        let oil = sumi_core::presets::builtin_preset(3, 5).unwrap();
        let original: CustomTool = serde_json::from_value(serde_json::json!({
            "set": 3, "cell": 5, "uid": CustomTool::legacy_uid(3, 5, false),
            "name": oil.name, "params": oil.previous_params()
        }))
        .unwrap();
        let mut edited = original.clone();
        edited.params.size = 37.0;
        let mut duplicate = original.clone();
        duplicate.uid = 1 << 32;
        let mut saved_oil = original.clone();
        saved_oil.recorded = Some(original.params.clone());
        let saved_marker = ToolKind::Marker.previous_basic_preset();
        let mut pencil = ToolKind::Pencil.previous_basic_preset();
        pencil.size = 28.0;
        let mut file = ToolsFile {
            brushes: vec![
                early_basic(ToolKind::Watercolor),
                ToolKind::Brush.previous_basic_preset(),
                pencil.clone(),
                saved_marker.clone(),
            ],
            recorded: Recorded {
                brushes: vec![saved_marker.clone()],
                ..Default::default()
            },
            custom: vec![
                original,
                edited.clone(),
                duplicate.clone(),
                saved_oil.clone(),
            ],
            ..ToolsFile::default()
        };
        file.upgrade_factory_brushes();
        assert_eq!(
            file.brushes,
            [
                ToolKind::Watercolor.basic_preset(),
                ToolKind::Brush.basic_preset(),
                pencil,
                saved_marker
            ]
        );
        assert_eq!(file.custom[0].params, oil.params());
        assert_eq!(file.custom[1..], [edited, duplicate, saved_oil]);
        file.custom[0].params = oil.previous_params();
        let saved = file.clone();
        file.upgrade_factory_brushes();
        assert_eq!(file, saved);
    }

    #[test]
    fn factory_names_follow_identity_and_preserve_user_names() {
        let mut cell: CustomTool = serde_json::from_value(serde_json::json!({
            "uid": CustomTool::legacy_uid(2, 18, false), "set": 2, "cell": 18,
            "name": "蜡笔", "params": ToolKind::Pencil.preset()
        }))
        .unwrap();
        assert_eq!(
            crate::i18n::tr_in(crate::i18n::Lang::En, cell.factory_name().unwrap()),
            "Crayon"
        );
        cell.cell = 3;
        assert_eq!(cell.factory_name(), Some("蜡笔"));
        cell.name = "水彩".into();
        assert_eq!(cell.factory_name(), None);
        assert_eq!(cell.display_name(), "水彩");
        cell.name = "蜡笔".into();
        cell.uid = 1 << 32;
        assert_eq!(cell.factory_name(), None);
    }

    #[test]
    fn factory_tools_keep_their_identity_when_they_change_places() {
        let preset = |cell| sumi_core::presets::builtin_preset(3, cell).unwrap();
        let mut oil: CustomTool = serde_json::from_value(serde_json::json!({
            "uid": CustomTool::legacy_uid(3, 5, false), "set": 3, "cell": 5,
            "name": preset(5).name, "params": ToolKind::Pencil.preset()
        }))
        .unwrap();
        assert_ne!(preset(5).params(), preset(6).params());
        oil.cell = 6; // swapped with its neighbour in the tool manager
        assert_eq!(oil.initial_params(), preset(5).params());
        let mut own = oil.clone();
        (own.uid, own.cell) = (1 << 32, 5);
        assert!(own.factory_preset().is_none(), "can be deleted");
        assert_eq!(own.initial_params(), ToolKind::Pencil.basic_preset());
    }

    #[test]
    fn rejected_tools_settings_are_preserved() {
        let path =
            std::env::temp_dir().join(format!("sumi-tool-limits-{}.json", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(sumi_core::io::MAX_SETTINGS_BYTES + 1).unwrap();
        drop(file);
        assert!(ToolsFile::load(&path).is_none());
        assert!(ToolsFile::default().save(&path).is_err());
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            sumi_core::io::MAX_SETTINGS_BYTES + 1
        );
        let value = ToolsFile {
            extra_sets: vec![String::new(); 257],
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&value).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert!(ToolsFile::load(&path).is_none());
        assert!(ToolsFile::default().save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let bytes = serde_json::to_vec(&serde_json::json!({"custom": [{
            "name": "bad cell", "params": ToolKind::Pencil.preset(), "set": 0, "cell": usize::MAX
        }]}))
        .unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert!(ToolsFile::load(&path).is_none());
        assert!(ToolsFile::default().save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_failed_save_waits_and_is_reported_once() {
        let start = Instant::now();
        let mut retry = SaveRetry::default();
        assert!(retry.due(start));
        assert!(retry.failed(start, "read-only"));
        assert!(!retry.due(start + Duration::from_secs(29)));
        let next = start + SaveRetry::PAUSE;
        assert!(retry.due(next));
        assert!(!retry.failed(next, "read-only"), "already shown");
        assert!(!retry.due(next));
        assert!(retry.failed(next, "disk full"));
    }

    #[test]
    fn failed_tool_save_keeps_the_previous_snapshot_for_retry() {
        let path = std::env::temp_dir().join(format!("sumi-tool-retry-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let mut saved = ToolsFile::default();
        let edited = ToolsFile {
            extra_sets: vec!["imported".into()],
            ..Default::default()
        };
        assert!(edited.clone().save_if_changed(&mut saved, &path).is_err());
        assert_eq!(saved, ToolsFile::default());
        std::fs::remove_dir(&path).unwrap();
        edited.clone().save_if_changed(&mut saved, &path).unwrap();
        assert_eq!(ToolsFile::load(&path), Some(edited.clone()));
        assert_eq!(saved, edited);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn tools_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("sumi-tools-{}", std::process::id()));
        let path = dir.join("tools.json");
        let mut pencil = ToolKind::Pencil.preset();
        pencil.details.stabilizer_mode = StabilizerMode::Normal;
        let f = ToolsFile {
            brush_revision: ToolsFile::BRUSH_REVISION,
            brushes: ToolKind::ALL.iter().map(|t| t.preset()).collect(),
            custom: vec![CustomTool {
                name: "勾线".into(),
                uid: 77,
                link: None,
                smoothing: Some(5),
                note: "细".into(),
                params: pencil,
                set: 0,
                cell: 8,
                pen: None,
                shape: false,
                role: None,
                recorded: None,
            }],
            stabilizer: 5,
            pen_curve_interpolation: true,
            pen_stabilizer_mode: StabilizerMode::Ver1,
            size_mult: vec![(ToolKind::Pencil, 0.1)],
            tool: ToolKind::Brush,
            custom_active: Some(0),
            sel_brushes: crate::app::default_sel_brushes().to_vec(),
            selection_ellipse: true,
            gestures: ToolGestures::default(),
            wand: Default::default(),
            bucket: Default::default(),
            extra_sets: vec!["导入的组".into()],
            recorded: Recorded::default(),
            pen_brushes: vec![Some(ToolKind::Pencil.preset())],
            gradient: sumi_core::saitool::GradientSettings {
                s_curve: true,
                ..Default::default()
            },
        };
        f.save(&path).unwrap();
        assert_eq!(ToolsFile::load(&path), Some(f.clone()));
        let old = serde_json::to_value(&f).unwrap();
        assert!(
            old["custom"][0].get("shape").is_none(),
            "older files stay as they were"
        );
        assert!(old["custom"][0].get("role").is_none());
        assert!(old["custom"][0].get("recorded").is_none());
        // files written before 记录 / 还原 existed still load
        let mut before = old.clone();
        before.as_object_mut().unwrap().remove("recorded");
        assert_eq!(serde_json::from_value::<ToolsFile>(before).unwrap(), f);
        assert_eq!(serde_json::from_value::<ToolsFile>(old).unwrap(), f);
        let legacy: ToolsFile = serde_json::from_value(serde_json::json!({
            "brushes": [{"tool": "pencil", "details": {}}]
        }))
        .unwrap();
        assert_eq!(legacy.pen_stabilizer_mode, StabilizerMode::Inherit);
        assert_eq!(
            legacy.brushes[0].details.stabilizer_mode,
            StabilizerMode::Inherit
        );
        let mut kept = f.clone();
        let thick = BrushParams {
            size: 42.0,
            ..ToolKind::Pencil.preset()
        };
        kept.custom[0].recorded = Some(thick.clone());
        kept.recorded.brushes.push(thick.clone());
        kept.recorded.sel[1] = Some(ToolKind::Eraser.preset());
        kept.recorded.pen[0] = Some(thick);
        kept.save(&path).unwrap();
        assert_eq!(ToolsFile::load(&path), Some(kept));
        let mut roles = f;
        for role in [
            ToolRole::SelectionPen { eraser: true },
            ToolRole::Bucket(
                sumi_core::saitool::to_bucket(
                    &sumi_core::saitool::parse_tool("tidstr=S:bucket").unwrap(),
                )
                .unwrap(),
            ),
            ToolRole::Gradient(sumi_core::saitool::GradientSettings {
                circular: true,
                ..Default::default()
            }),
        ] {
            roles.custom[0].role = Some(role);
            roles.save(&path).unwrap();
            assert_eq!(ToolsFile::load(&path), Some(roles.clone()));
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn custom_brush_settings_only_apply_to_the_current_layer_category() {
        use crate::app::pen::{PenKind, PenMode, PenTool};
        let mut cell: CustomTool = serde_json::from_value(serde_json::json!({
            "name": "copy", "params": ToolKind::Pencil.preset(), "set": 0, "cell": 8
        }))
        .unwrap();
        let pen = PenKind {
            tool: PenTool::Pen,
            mode: PenMode::Basic,
        };
        for (category, shape, kind) in [
            (ToolCategory::Raster, false, None),
            (ToolCategory::Pen, false, Some(pen)),
            (ToolCategory::Shape, true, Some(pen)),
        ] {
            cell.shape = shape;
            cell.pen = kind;
            for grid in [ToolCategory::Raster, ToolCategory::Pen, ToolCategory::Shape] {
                assert_eq!(cell.usable_on(grid, 0, None), category == grid);
            }
        }
        cell.shape = false;
        cell.pen = None;
        cell.uid = CustomTool::factory_selection_uid(false);
        cell.role = Some(ToolRole::SelectionPen { eraser: false });
        assert!(cell.usable_on(ToolCategory::Pen, 2, Some(false)));
        assert!(!cell.usable_on(ToolCategory::Shape, 2, Some(false)));
    }

    #[test]
    fn shape_tools_save_reload_and_stay_in_their_category() {
        use crate::app::pen::{PenKind, PenMode, PenTool};
        let dir = std::env::temp_dir().join(format!("sumi-shape-tools-{}", std::process::id()));
        let path = dir.join("tools.json");
        let tool = |shape: bool, tool: PenTool, mode: PenMode| CustomTool {
            name: "形状".into(),
            uid: 1 << 33,
            link: None,
            smoothing: None,
            note: "填充".into(),
            params: crate::app::pen::PenState::default().brushes[tool.slot()].clone(),
            set: 0,
            cell: 9,
            pen: Some(PenKind { tool, mode }),
            shape,
            role: None,
            recorded: None,
        };
        let shape = tool(true, PenTool::Curve, PenMode::Basic);
        let line = tool(false, PenTool::Curve, PenMode::Basic);
        assert_eq!(shape.category(), ToolCategory::Shape);
        assert_eq!(line.category(), ToolCategory::Pen);
        assert!(shape.valid_shape());
        assert!(!tool(true, PenTool::Pressure, PenMode::Basic).valid_shape());
        assert!(!tool(true, PenTool::Pen, PenMode::Binary).valid_shape());
        let f = ToolsFile {
            custom: vec![shape.clone()],
            ..Default::default()
        };
        f.save(&path).unwrap();
        let loaded = ToolsFile::load(&path).unwrap();
        assert_eq!(loaded.custom, vec![shape]);
        assert_eq!(
            serde_json::to_value(&f).unwrap()["custom"][0]["shape"],
            true
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    fn fault_dir(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("sumi-tools-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tools.json");
        (dir, path)
    }

    fn custom(name: &str, cell: usize) -> CustomTool {
        CustomTool {
            name: name.into(),
            uid: (1 << 32) + cell as u64,
            link: None,
            smoothing: None,
            note: String::new(),
            params: ToolKind::Pencil.preset(),
            set: 0,
            cell,
            pen: None,
            shape: false,
            role: None,
            recorded: None,
        }
    }

    /// FA-06: a tool file that cannot be parsed was replaced by the factory
    /// tools without a copy, a few frames after the start.
    #[test]
    fn an_unreadable_tool_file_is_copied_before_it_is_replaced() {
        for (i, bytes) in [&b"{\"custom\":["[..], b"", b"\xFF\xFE", b"7"]
            .into_iter()
            .enumerate()
        {
            let (dir, path) = fault_dir(&format!("broken-{i}"));
            std::fs::write(&path, bytes).unwrap();
            assert!(ToolsFile::load(&path).is_none());
            ToolsFile::default().save(&path).unwrap();
            assert_eq!(
                std::fs::read(dir.join("tools.json.broken")).ok().as_deref(),
                Some(bytes)
            );
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// FA-07: one tool of a kind this version does not know used to take
    /// all of the user's tools with it.
    #[test]
    fn one_damaged_tool_leaves_the_others() {
        let (dir, path) = fault_dir("one-damaged");
        let file = ToolsFile {
            custom: vec![custom("a", 8), custom("b", 9), custom("c", 10)],
            custom_active: Some(2),
            extra_sets: vec!["mine".into(), "x".into(), "last".into()],
            stabilizer: 7,
            ..Default::default()
        };
        let mut json = serde_json::to_value(&file).unwrap();
        json["custom"][1]["params"]["tool"] = "hologram".into();
        json["extra_sets"][1] = false.into();
        json["gestures"]["zoom_drag"] = "Spin".into();
        json["brush_revision"] = 1.into();
        let bytes = serde_json::to_vec(&json).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let loaded = ToolsFile::load(&path).expect("the rest is readable");
        let names: Vec<_> = loaded.custom.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "c"]);
        assert_eq!(loaded.custom_active, Some(1), "still tool c");
        assert_eq!(loaded.stabilizer, 7);
        // sets are known by position
        assert_eq!(loaded.extra_sets.len(), 3);
        assert_eq!(loaded.extra_sets[2], "last");
        loaded.save(&path).unwrap();
        assert_eq!(std::fs::read(dir.join("tools.json.broken")).unwrap(), bytes);
        assert_eq!(ToolsFile::load(&path), Some(loaded));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The pen layer's basic tools used to start with their factory size and
    /// density each time, unlike every other tool.
    #[test]
    fn pen_layer_brushes_are_kept_and_a_damaged_one_costs_only_itself() {
        let (dir, path) = fault_dir("pen-brushes");
        let factory = crate::app::pen::PenState::default().brushes;
        let mut edited = factory.clone();
        for (brush, size) in edited.iter_mut().zip([6.0, 20.0, 3.0]) {
            brush.size = size;
        }
        let file = ToolsFile {
            pen_brushes: edited.iter().cloned().map(Some).collect(),
            ..Default::default()
        };
        file.save(&path).unwrap();
        let mut brushes = factory.clone();
        take_pen_brushes(&mut brushes, &ToolsFile::load(&path).unwrap().pen_brushes);
        assert_eq!(brushes, edited);

        let mut json = serde_json::to_value(&file).unwrap();
        json["pen_brushes"][0]["tool"] = "hologram".into();
        json["pen_brushes"][2]["size"] = 1e9.into();
        let bytes = serde_json::to_vec(&json).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let loaded = ToolsFile::load(&path).unwrap();
        let mut brushes = factory.clone();
        take_pen_brushes(&mut brushes, &loaded.pen_brushes);
        assert_eq!(brushes[0], factory[0]);
        assert_eq!(brushes[1], edited[1]);
        assert_eq!(brushes[2], factory[2]);
        loaded.save(&path).unwrap();
        assert_eq!(std::fs::read(dir.join("tools.json.broken")).unwrap(), bytes);

        // a file from before they were saved
        json.as_object_mut().unwrap().remove("pen_brushes");
        json.as_object_mut().unwrap().remove("gradient");
        let old: ToolsFile = serde_json::from_value(json).unwrap();
        assert!(old.pen_brushes.is_empty());
        assert_eq!(old.gradient, Default::default());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Tools that decode but cannot be used (a brush size out of range) are
    /// dropped when the file is taken over, so the original is kept too.
    #[test]
    fn tools_dropped_for_their_settings_are_kept_in_a_copy() {
        let (dir, path) = fault_dir("invalid-params");
        let mut bad = custom("huge", 8);
        bad.params.size = 1e9;
        let file = ToolsFile {
            custom: vec![bad],
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&file).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        ToolsFile::load(&path).unwrap();
        ToolsFile::default().save(&path).unwrap();
        assert_eq!(std::fs::read(dir.join("tools.json.broken")).unwrap(), bytes);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn additions_stop_where_the_file_would_be_refused() {
        let (tools, sets) = (ToolsFile::MAX_TOOLS, ToolsFile::MAX_SETS);
        assert_eq!(ToolsFile::over_limit(tools, sets), None);
        assert!(ToolsFile::over_limit(tools + 1, sets).is_some());
        assert!(ToolsFile::over_limit(tools, sets + 1).is_some());
        let file = ToolsFile {
            custom: vec![custom("a", 8); tools],
            extra_sets: vec!["g".into(); sets],
            ..Default::default()
        };
        assert!(file.within_limits());
    }

    /// FA-05 for the tools: a file the next start refuses is not written.
    #[test]
    fn tools_over_the_limits_are_not_written() {
        let (dir, path) = fault_dir("over-limit");
        ToolsFile::default().save(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        let file = ToolsFile {
            extra_sets: vec![String::new(); 257],
            ..Default::default()
        };
        assert!(file.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
