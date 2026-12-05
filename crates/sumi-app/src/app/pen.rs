//! The tools of a 钢笔图层 (SAI shows them in the tool grid instead of the
//! brushes while a pen layer is active): 钢笔 draws lines that become
//! curves when the pen lifts, 修正液 deletes the lines it touches, 修改线
//! and 改颜色 give touched lines the current width / color, 编辑路径 moves
//! nodes and lines, 笔压 changes a node's pressure, 曲线 / 折线 place nodes
//! by clicking. Every edit is a core pen command; a drag is one undo step.
//! The tool groups 基本 / 二值 / Ver.1 (SAI's tabs on a pen layer) draw
//! normal, binary (no anti-aliasing) or SAI-1-curve lines.

mod drag;
mod finish;
mod overlay;
mod press;
mod pressure;
mod selection;
mod stroke;
mod tools;

use std::sync::Arc;

use eframe::egui::{self, Pos2};
use serde::{Deserialize, Serialize};
use sumi_core::brush::HARDNESS_STEPS;
use sumi_core::linework::geometry::{GeometryEdit, HandleMode, NodeRef};
use sumi_core::linework::{EraseExtent, Linework, PenCurve, PenNode};
use sumi_core::linework::{PressureChange, PressureChannel, PressureEdit};
use sumi_core::symmetry::Symmetry;
use sumi_core::{BrushParams, Command, LayerId, ToolKind};

use super::App;
use crate::i18n::{tr, trc};

/// The pen layer tools, in SAI's grid order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PenTool {
    /// 钢笔
    Pen,
    /// 修正液: deletes touched lines.
    Eraser,
    /// 修改线: gives touched lines the tool's width.
    Weight,
    /// 改颜色: gives touched lines the current color.
    Recolor,
    /// 编辑路径
    Edit,
    /// 笔压
    Pressure,
    /// 曲线: click nodes of a smooth curve.
    Curve,
    /// 折线: click corners of a polyline.
    Polyline,
}

/// The tool group (tab) on a pen layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PenMode {
    #[default]
    Basic,
    /// 二值: lines without anti-aliasing.
    Binary,
    /// Ver.1: SAI 1's curve.
    Ver1,
}

impl PenMode {
    pub const ALL: [PenMode; 3] = [PenMode::Basic, PenMode::Binary, PenMode::Ver1];
}

pub use sumi_core::linework::PenLayerScope as EraseTarget;

/// A custom pen tool's kind (saved in `tools.json`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PenKind {
    pub tool: PenTool,
    #[serde(default)]
    pub mode: PenMode,
}

impl PenTool {
    /// Which settings the tool panel shows: 0 lines, 1 修正液, 2 修改线.
    pub fn slot(self) -> usize {
        match self {
            PenTool::Eraser => 1,
            PenTool::Weight => 2,
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PathEditMode {
    #[default]
    Edit,
    MoveNode,
    DeleteNode,
    Deform,
    Anchor,
    MovePath,
    Duplicate,
    DeletePath,
    Connect,
    Corner,
    MoveShape,
}
impl PathEditMode {
    pub const OPTIONS: PathEditOptions = PathEditOptions;
}

/// Resolve the labels each time the tool panel iterates over its options.
pub struct PathEditOptions;

impl IntoIterator for PathEditOptions {
    type Item = (PathEditMode, &'static str);
    type IntoIter = std::array::IntoIter<Self::Item, 11>;

    fn into_iter(self) -> Self::IntoIter {
        use PathEditMode::*;
        [
            (Edit, trc("路径编辑", "选择")),
            (MoveNode, tr("添加／移动锚点 (Ctrl)")),
            (DeleteNode, tr("删除锚点／曲线 (Alt)")),
            (Deform, tr("宏变形 (Shift)")),
            (Anchor, tr("切换变形支点")),
            (MovePath, tr("移动路径")),
            (Duplicate, tr("复制移动路径")),
            (DeletePath, tr("删除路径")),
            (Connect, tr("连接路径")),
            (Corner, tr("切换锐角点")),
            (MoveShape, tr("移动图形")),
        ]
        .into_iter()
    }
}

enum BoxMode {
    Nodes,
    Segments,
    Paths,
    Subtract,
}

enum PathGesture {
    Box {
        mode: BoxMode,
    },
    Duplicate(u32),
    MoveShape(u32),
    Connect(NodeRef),
    Handle {
        target: NodeRef,
        incoming: bool,
        mode: HandleMode,
        initial: [f64; 2],
    },
    Deform {
        pending_shift_click: bool,
        target: NodeRef,
        fraction: Option<f64>,
    },
}

struct PathDrag {
    layer: LayerId,
    start: Pos2,
    end: Pos2,
    gesture: PathGesture,
    edit: Option<GeometryEdit>,
    preview: Option<Arc<Linework>>,
}

/// What a press on the canvas started.
enum Drag {
    Outline {
        layer: LayerId,
        symmetry: Option<Symmetry>,
        points: Vec<Pos2>,
    },
    Geometry(PathDrag),
    /// 修正液 / 修改线 / 改颜色: the last point and the paths already done.
    Touch {
        layer: LayerId,
        last: Pos2,
        done: Vec<u32>,
        key: u64,
    },
    /// 编辑路径: a node.
    Node {
        layer: LayerId,
        path: u32,
        node: usize,
        nodes: Vec<PenNode>,
        key: u64,
    },
    /// 编辑路径: a whole line (from where it was grabbed).
    Line {
        layer: LayerId,
        path: u32,
        from: Pos2,
        applied: egui::Vec2,
        snap: bool,
        key: u64,
    },
    PressureBox {
        layer: LayerId,
        start: Pos2,
        end: Pos2,
        subtract: bool,
    },
    Pressure {
        layer: LayerId,
        targets: Vec<(PressureTarget, f32)>,
        channel: PressureChannel,
        start_x: f32,
        last_delta: f32,
        key: u64,
    },
    SlidePressure {
        layer: LayerId,
        targets: Vec<(PressureTarget, u32, f64)>,
        from: Pos2,
        chord: egui::Vec2,
        last_delta: f64,
        key: u64,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PressureTarget {
    layer: LayerId,
    path: u32,
    node: u32,
    point: Option<u32>,
}

impl PressureTarget {
    fn change(self, edit: PressureEdit) -> PressureChange {
        PressureChange {
            path: self.path,
            node: self.node,
            edit,
        }
    }
    fn command(self, edit: PressureEdit) -> Command {
        Command::EditPenPressure {
            layer: self.layer,
            changes: vec![self.change(edit)],
        }
    }
}

pub struct PenState {
    pub tool: PenTool,
    pub mode: PenMode,
    pub curve: PenCurve,
    /// The pen tab shown (0 基本, 1 二值, 2 Ver.1).
    pub tab: usize,
    /// 图层纸张质感的影响 of new lines (0..=1).
    pub paper: f32,
    /// 消除线尾: cut the hooks at the ends of a stroke.
    pub trim_hooks: bool,
    /// 画面上的容差: the tolerance is in screen pixels.
    pub tolerance_screen: bool,
    pub pressure_channel: PressureChannel,
    pub edit_mode: PathEditMode,
    pub erase_target: EraseTarget,
    pub erase_extent: EraseExtent,
    pub intersection_source: Option<EraseTarget>,
    /// Settings per slot (see [`PenTool::slot`]); only size, density,
    /// hardness and their pressure parts are used.
    pub brushes: [BrushParams; 3],
    /// 矢量化: how far the curve may stray from the stroke (px).
    pub tolerance: f32,
    /// 矢量化: keep pressure changes between nodes.
    pub pressure_points: bool,
    pub(super) gestures: PenGestures,
    /// The tool before the pen's eraser end chose 修正液.
    pub tail_saved: Option<PenTool>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SelectedNode {
    path: u32,
    id: u32,
}

impl SelectedNode {
    fn from_index(w: &Linework, n: NodeRef) -> Option<Self> {
        let (s, p) = w.find_path(n.path)?;
        Some(Self {
            path: n.path,
            id: w.shapes[s].paths[p].points.get(n.node)?.id,
        })
    }

    fn resolve(self, w: &Linework) -> Option<NodeRef> {
        let (s, p) = w.find_path(self.path)?;
        let node = w.shapes[s].paths[p]
            .points
            .iter()
            .position(|p| p.id == self.id)?;
        Some(NodeRef {
            path: self.path,
            node,
        })
    }
}

#[derive(Default)]
pub(super) struct PenGestures {
    drag: Option<Drag>,
    /// 曲线 / 折线 in progress: the layer and the clicked points.
    clicks: Option<(LayerId, Vec<PenNode>, Option<Symmetry>)>,
    seq: u64,
    selected: Option<(LayerId, SelectedNode)>,
    pressure_selection: Vec<PressureTarget>,
    group: Vec<SelectedNode>,
    group_layer: Option<LayerId>,
    figure_selection: Vec<(LayerId, u32)>,
}

impl Default for PenState {
    fn default() -> Self {
        let line = |size: f32| BrushParams {
            tool: ToolKind::Pencil,
            size,
            hardness: 1.0,
            min_size: 0.0,
            size_by_pressure: true,
            density_by_pressure: false,
            ..BrushParams::default()
        };
        PenState {
            tool: PenTool::Pen,
            mode: PenMode::Basic,
            curve: PenCurve::Normal,
            tab: 0,
            paper: 1.0,
            trim_hooks: true,
            tolerance_screen: false,
            pressure_channel: PressureChannel::Width,
            edit_mode: PathEditMode::Edit,
            erase_target: EraseTarget::Current,
            erase_extent: EraseExtent::Touched,
            intersection_source: None,
            // SAI's basic pen-layer tools: pen and modify
            // 1 px with pressure on size, the eraser 50 px without.
            brushes: [
                line(1.0),
                BrushParams {
                    size_by_pressure: false,
                    ..line(50.0)
                },
                line(1.0),
            ],
            tolerance: 1.0,
            pressure_points: true,
            gestures: PenGestures::default(),
            tail_saved: None,
        }
    }
}

/// Sumi hit radius in screen pixels. The native point/curve hit radii are unconfirmed.
const REACH: f32 = 6.0;

impl App {
    fn pen_key(&mut self) -> u64 {
        self.pen.gestures.seq += 1;
        0x5045_4e00_0000_0000 | self.pen.gestures.seq
    }

    /// Locks and visibility, as for painting.
    fn pen_editable(&mut self, layer: LayerId) -> bool {
        let why = self.doc.layer_edit_problem(layer, false, false, false);
        if let Some(w) = why {
            self.status = w.into();
        }
        why.is_none()
    }
}

/// A brush's hardness as SAI's step 0..=4.
fn hardness_step(b: &BrushParams) -> u8 {
    HARDNESS_STEPS
        .iter()
        .position(|h| (h - b.hardness).abs() < 1e-3)
        .unwrap_or(4) as u8
}
