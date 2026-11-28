//! Default raster and pen tool-set cells.

use crate::app::CanvasTool;
use crate::app::pen::{PenMode, PenTool};
use crate::i18n::{tr, trc};
use crate::ui::icons::Icon;
use sumi_core::ToolKind;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Sel {
    Brush(ToolKind),
    Preset(usize, usize),
    Canvas(CanvasTool),
    /// 选区笔 (false) / 选区擦 (true).
    Pen(bool),
    /// A 钢笔图层 tool of a group.
    Line(PenTool, PenMode),
}

pub(super) struct Cell {
    pub(super) name: &'static str,
    pub(super) tool: Option<Sel>,
    pub(super) icon: Option<Icon>,
    pub(super) blue: bool,
}

const fn cell(name: &'static str, tool: Option<Sel>, icon: Option<Icon>) -> Cell {
    Cell {
        name,
        tool,
        icon,
        blue: false,
    }
}

const fn blue(name: &'static str, icon: Icon, eraser: bool) -> Cell {
    Cell {
        name,
        tool: Some(Sel::Pen(eraser)),
        icon: Some(icon),
        blue: true,
    }
}

const EMPTY: Cell = cell("", None, None);

/// A built-in preset's name in the interface language. sumi-core keeps the
/// Chinese names (they are data there); the list makes the translation
/// files cover them (`// i18n: key`), and a test keeps it complete.
fn preset_name(name: &'static str) -> &'static str {
    const NAMES: [&str; 7] = [
        "画布＋丙烯",   // i18n: key
        "图画纸＋丙烯", // i18n: key
        "蜡笔",         // i18n: key
        "水彩",         // i18n: key
        "油画",         // i18n: key
        "水粉",         // i18n: key
        "粉笔",         // i18n: key
    ];
    // the other presets share their names with the default cells above
    let _keys_for_the_translation_files = NAMES;
    tr(name)
}

/// The cells of each tool set (rows of four), as SAI 2's defaults.
pub(super) fn tool_set(set: usize) -> Vec<Cell> {
    use Icon::*;
    let b = |n, k| cell(n, Some(Sel::Brush(k)), None);
    match set {
        0 => vec![
            Cell {
                icon: Some(GPencil),
                ..b(trc("格子", "铅笔"), ToolKind::Pencil)
            },
            Cell {
                icon: Some(GAirbrush),
                ..b(trc("格子", "喷枪"), ToolKind::Airbrush)
            },
            Cell {
                icon: Some(GBrush),
                ..b(trc("格子", "画笔"), ToolKind::Brush)
            },
            Cell {
                icon: Some(GWater),
                ..b(trc("格子", "水彩笔"), ToolKind::Watercolor)
            },
            Cell {
                icon: Some(GMarker),
                ..b(trc("格子", "马克笔"), ToolKind::Marker)
            },
            Cell {
                icon: Some(GEraser),
                ..b(trc("格子", "橡皮擦"), ToolKind::Eraser)
            },
            blue(trc("格子", "选区笔"), GSelPen, false),
            blue(trc("格子", "选区擦"), GSelEraser, true),
            EMPTY,
            cell(
                trc("格子", "油漆桶"),
                Some(Sel::Canvas(CanvasTool::Bucket)),
                Some(GBucket),
            ),
            cell(
                trc("格子", "渐变"),
                Some(Sel::Canvas(CanvasTool::Gradient)),
                Some(GGradient),
            ),
            cell(
                trc("格子", "模糊"),
                Some(Sel::Brush(ToolKind::Blur)),
                Some(GBlur),
            ),
            Cell {
                icon: Some(GFx),
                ..b(trc("格子", "特效笔"), ToolKind::EffectPen)
            },
            Cell {
                icon: Some(GScatter),
                ..b(trc("格子", "散布"), ToolKind::Scatter)
            },
            cell(
                trc("格子", "涂抹"),
                Some(Sel::Brush(ToolKind::Smudge)),
                Some(ToolHand),
            ),
            EMPTY,
        ],
        1 => vec![
            Cell {
                icon: Some(GPencil),
                ..b(trc("格子", "二值笔"), ToolKind::Binary)
            },
            EMPTY,
            EMPTY,
            Cell {
                icon: Some(GPencil),
                ..b(trc("格子", "像素画"), ToolKind::PixelPen)
            },
            EMPTY,
            Cell {
                icon: Some(GEraser),
                ..b(trc("格子", "二值橡皮擦"), ToolKind::BinaryEraser)
            },
            blue(trc("格子", "选区笔"), GSelPen, false),
            blue(trc("格子", "选区擦"), GSelEraser, true),
            EMPTY,
            cell(
                trc("格子", "油漆桶"),
                Some(Sel::Canvas(CanvasTool::Bucket)),
                Some(GBucket),
            ),
            EMPTY,
            EMPTY,
        ],
        2 | 3 => {
            let mut cells: Vec<_> = (0..if set == 2 { 20 } else { 12 })
                .map(|_| cell("", None, None))
                .collect();
            for p in sumi_core::presets::BUILTIN_PRESETS
                .iter()
                .filter(|p| p.set == set)
            {
                let icon = match p.tool {
                    ToolKind::Airbrush => GAirbrush,
                    ToolKind::Brush => GBrush,
                    ToolKind::Watercolor => GWater,
                    ToolKind::Marker => GMarker,
                    ToolKind::Eraser => GEraser,
                    _ => GPencil,
                };
                cells[p.cell] = cell(
                    preset_name(p.name),
                    Some(Sel::Preset(set, p.cell)),
                    Some(icon),
                );
            }
            if set == 2 {
                cells[8] = cell(
                    trc("格子", "油漆桶"),
                    Some(Sel::Canvas(CanvasTool::Bucket)),
                    Some(GBucket),
                );
            }
            cells
        }
        // imported SAI tool groups: only custom tools
        _ => Vec::new(),
    }
}

/// The cells shown while a 钢笔图层 is active: SAI 2024's 基本, 二值
/// (binary lines) and Ver.1 (SAI 1's curve) groups.
pub(super) fn pen_set(tab: usize) -> Vec<Cell> {
    use Icon::*;
    let mode = PenMode::ALL[tab.min(2)];
    let l = |n, t, icon| cell(n, Some(Sel::Line(t, mode)), Some(icon));
    let binary = mode == PenMode::Binary;
    vec![
        l(
            if binary {
                trc("格子", "二值描线笔")
            } else {
                trc("格子", "钢笔")
            },
            PenTool::Pen,
            GPencil,
        ),
        l(
            if binary {
                trc("格子", "二值修正液")
            } else {
                trc("格子", "修正液")
            },
            PenTool::Eraser,
            GEraser,
        ),
        l(trc("格子", "修改线"), PenTool::Weight, GMarker),
        l(trc("格子", "改颜色"), PenTool::Recolor, GBrush),
        l(trc("格子", "编辑路径"), PenTool::Edit, ToolMove),
        l(trc("格子", "笔压"), PenTool::Pressure, Pressure),
        blue(trc("格子", "选区笔"), GSelPen, false),
        blue(trc("格子", "选区擦"), GSelEraser, true),
        l(
            if binary {
                trc("格子", "二值曲线")
            } else {
                trc("格子", "曲线")
            },
            PenTool::Curve,
            GPencil,
        ),
        l(
            if binary {
                trc("格子", "二值折线")
            } else {
                trc("格子", "折线")
            },
            PenTool::Polyline,
            GPencil,
        ),
    ]
}

/// Shape-layer tools share path gestures, with filled drawing semantics.
pub(super) fn shape_set() -> Vec<Cell> {
    use Icon::*;
    let l = |n, t, icon| cell(n, Some(Sel::Line(t, PenMode::Basic)), Some(icon));
    vec![
        l(trc("格子", "自由线"), PenTool::Pen, GPencil),
        l(trc("格子", "创建路径"), PenTool::Curve, GPencil),
        l(trc("格子", "编辑路径"), PenTool::Edit, ToolMove),
        l(trc("格子", "改颜色"), PenTool::Recolor, GBrush),
        blue(trc("格子", "选区笔"), GSelPen, false),
        blue(trc("格子", "选区擦"), GSelEraser, true),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_factory_preset_has_a_selectable_named_cell() {
        for p in sumi_core::presets::BUILTIN_PRESETS {
            let cells = tool_set(p.set);
            assert_eq!(cells[p.cell].name, p.name);
            assert!(cells[p.cell].tool == Some(Sel::Preset(p.set, p.cell)));
        }
    }

    #[test]
    fn every_factory_preset_name_is_translated() {
        for p in sumi_core::presets::BUILTIN_PRESETS {
            assert!(
                crate::i18n::translation(crate::i18n::Lang::En, p.name).is_some(),
                "en.txt lacks the preset name {}",
                p.name
            );
        }
    }
}
