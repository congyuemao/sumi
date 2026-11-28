use super::{Action, ActionText, DefaultChord};
use crate::i18n::tr;

// SAI 2's shortcut commands (88 slots) with their default keys, then the
// basic tool commands. Empty tool slots are not actions. Tool display texts
// are Chinese names for the tool identifiers.
pub(super) const ACTIONS: &[Action] = &[
    Action {
        id: "Window_ShowPanels",
        text: ActionText(|| tr("显示所有的操作面板")),
        default: &[DefaultChord::new("Tab", 0)],
    },
    Action {
        id: "View_ZoomIN",
        text: ActionText(|| tr("以光标位置为中心放大")),
        default: &[
            DefaultChord::new("PageUp", 0),
            DefaultChord::new("Equals", 2),
        ],
    },
    Action {
        id: "View_ZoomOut",
        text: ActionText(|| tr("以光标位置为中心缩小")),
        default: &[
            DefaultChord::new("PageDown", 0),
            DefaultChord::new("Minus", 2),
        ],
    },
    Action {
        id: "View_Home",
        text: ActionText(|| tr("重置视图的显示位置")),
        default: &[DefaultChord::new("Home", 0)],
    },
    Action {
        id: "View_ScrollLeft",
        text: ActionText(|| tr("向左滚动视图")),
        default: &[DefaultChord::new("Left", 0)],
    },
    Action {
        id: "View_ScrollUp",
        text: ActionText(|| tr("向上滚动视图")),
        default: &[DefaultChord::new("Up", 0)],
    },
    Action {
        id: "View_ScrollRight",
        text: ActionText(|| tr("向右滚动视图")),
        default: &[DefaultChord::new("Right", 0)],
    },
    Action {
        id: "View_ScrollDown",
        text: ActionText(|| tr("向下滚动视图")),
        default: &[DefaultChord::new("Down", 0)],
    },
    Action {
        id: "Layer_Erase",
        text: ActionText(|| tr("清除图层")),
        default: &[DefaultChord::new("Delete", 0)],
    },
    Action {
        id: "Brush_SetDens100",
        text: ActionText(|| tr("将画笔浓度更改为 100")),
        default: &[DefaultChord::new("0", 0)],
    },
    Action {
        id: "Brush_SetDens010",
        text: ActionText(|| tr("将画笔浓度更改为 10")),
        default: &[DefaultChord::new("1", 0)],
    },
    Action {
        id: "Brush_SetDens020",
        text: ActionText(|| tr("将画笔浓度更改为 20")),
        default: &[DefaultChord::new("2", 0)],
    },
    Action {
        id: "Brush_SetDens030",
        text: ActionText(|| tr("将画笔浓度更改为 30")),
        default: &[DefaultChord::new("3", 0)],
    },
    Action {
        id: "Brush_SetDens040",
        text: ActionText(|| tr("将画笔浓度更改为 40")),
        default: &[DefaultChord::new("4", 0)],
    },
    Action {
        id: "Brush_SetDens050",
        text: ActionText(|| tr("将画笔浓度更改为 50")),
        default: &[DefaultChord::new("5", 0)],
    },
    Action {
        id: "Brush_SetDens060",
        text: ActionText(|| tr("将画笔浓度更改为 60")),
        default: &[DefaultChord::new("6", 0)],
    },
    Action {
        id: "Brush_SetDens070",
        text: ActionText(|| tr("将画笔浓度更改为 70")),
        default: &[DefaultChord::new("7", 0)],
    },
    Action {
        id: "Brush_SetDens080",
        text: ActionText(|| tr("将画笔浓度更改为 80")),
        default: &[DefaultChord::new("8", 0)],
    },
    Action {
        id: "Brush_SetDens090",
        text: ActionText(|| tr("将画笔浓度更改为 90")),
        default: &[DefaultChord::new("9", 0)],
    },
    Action {
        id: "Layer_Transfer",
        text: ActionText(|| tr("向下转写")),
        default: &[DefaultChord::new("F", 0)],
    },
    Action {
        id: "View_HRev",
        text: ActionText(|| tr("水平翻转")),
        default: &[DefaultChord::new("H", 0)],
    },
    Action {
        id: "Color_ExchgFgBg",
        text: ActionText(|| tr("交换前景色和背景色")),
        default: &[DefaultChord::new("X", 0)],
    },
    Action {
        id: "Window_FullScreen",
        text: ActionText(|| tr("全屏模式")),
        default: &[DefaultChord::new("F11", 0), DefaultChord::new("Tab", 1)],
    },
    Action {
        id: "Color_SwitchTrcol",
        text: ActionText(|| tr("切换前景色和透明色")),
        default: &[DefaultChord::new("Minus", 0)],
    },
    Action {
        id: "Brush_PrevPat",
        text: ActionText(|| tr("选择小一号的画笔大小")),
        default: &[DefaultChord::new("OpenBracket", 0)],
    },
    Action {
        id: "Brush_NextPat",
        text: ActionText(|| tr("选择大一号的画笔大小")),
        default: &[DefaultChord::new("CloseBracket", 0)],
    },
    Action {
        id: "View_RotCCW",
        text: ActionText(|| tr("逆时针旋转")),
        default: &[DefaultChord::new("PageUp", 1)],
    },
    Action {
        id: "View_RotCW",
        text: ActionText(|| tr("顺时针旋转")),
        default: &[DefaultChord::new("PageDown", 1)],
    },
    Action {
        id: "View_ResetAngle",
        text: ActionText(|| tr("重置视图的显示角度")),
        default: &[DefaultChord::new("Home", 1)],
    },
    Action {
        id: "View_Next",
        text: ActionText(|| tr("选择下一个视图")),
        default: &[DefaultChord::new("Tab", 2)],
    },
    Action {
        id: "Layer_CutNudgeLeft",
        text: ActionText(|| tr("剪切图像并向左移动")),
        default: &[DefaultChord::new("Left", 2), DefaultChord::new("Left", 3)],
    },
    Action {
        id: "Layer_CutNudgeUp",
        text: ActionText(|| tr("剪切图像并向上移动")),
        default: &[DefaultChord::new("Up", 2), DefaultChord::new("Up", 3)],
    },
    Action {
        id: "Layer_CutNudgeRight",
        text: ActionText(|| tr("剪切图像并向右移动")),
        default: &[DefaultChord::new("Right", 2), DefaultChord::new("Right", 3)],
    },
    Action {
        id: "Layer_CutNudgeDown",
        text: ActionText(|| tr("剪切图像并向下移动")),
        default: &[DefaultChord::new("Down", 2), DefaultChord::new("Down", 3)],
    },
    Action {
        id: "View_ScaleFit",
        text: ActionText(|| tr("按窗口大小缩放视图")),
        default: &[DefaultChord::new("0", 2)],
    },
    Action {
        id: "Edit_SelectAll",
        text: ActionText(|| tr("全选")),
        default: &[DefaultChord::new("A", 2)],
    },
    Action {
        id: "File_OpenCB",
        text: ActionText(|| tr("从剪贴板创建画布")),
        default: &[DefaultChord::new("B", 2)],
    },
    Action {
        id: "Edit_Copy",
        text: ActionText(|| tr("拷贝")),
        default: &[DefaultChord::new("C", 2)],
    },
    Action {
        id: "Selection_Erase",
        text: ActionText(|| tr("取消选择")),
        default: &[DefaultChord::new("D", 2)],
    },
    Action {
        id: "Layer_Merge",
        text: ActionText(|| tr("合并图层")),
        default: &[DefaultChord::new("E", 2)],
    },
    Action {
        id: "Selection_Show",
        text: ActionText(|| tr("显示选区边缘")),
        default: &[DefaultChord::new("H", 2)],
    },
    Action {
        id: "File_New",
        text: ActionText(|| tr("新建 ...")),
        default: &[DefaultChord::new("N", 2)],
    },
    Action {
        id: "File_Open",
        text: ActionText(|| tr("打开 ...")),
        default: &[DefaultChord::new("O", 2)],
    },
    Action {
        id: "Ruler_Show",
        text: ActionText(|| tr("显示尺子")),
        default: &[DefaultChord::new("R", 2)],
    },
    Action {
        id: "File_Save",
        text: ActionText(|| tr("保存 ...")),
        default: &[DefaultChord::new("S", 2)],
    },
    Action {
        id: "Layer_Transform",
        text: ActionText(|| tr("自由变换")),
        default: &[DefaultChord::new("T", 2)],
    },
    Action {
        id: "FltColor_HueSat",
        text: ActionText(|| tr("色相/饱和度 ...")),
        default: &[DefaultChord::new("U", 2)],
    },
    Action {
        id: "Edit_Paste",
        text: ActionText(|| tr("粘贴")),
        default: &[DefaultChord::new("V", 2)],
    },
    Action {
        id: "View_Close",
        text: ActionText(|| tr("关闭视图")),
        default: &[DefaultChord::new("W", 2)],
    },
    Action {
        id: "Edit_Cut",
        text: ActionText(|| tr("剪切")),
        default: &[DefaultChord::new("X", 2)],
    },
    Action {
        id: "Edit_Redo",
        text: ActionText(|| tr("重做")),
        default: &[DefaultChord::new("Y", 2)],
    },
    Action {
        id: "Edit_Undo",
        text: ActionText(|| tr("还原")),
        default: &[DefaultChord::new("Z", 2)],
    },
    Action {
        id: "Layer_MovOrdPrev",
        text: ActionText(|| tr("将图层的堆栈顺序前移一层")),
        default: &[DefaultChord::new("OpenBracket", 2)],
    },
    Action {
        id: "Layer_MovOrdNext",
        text: ActionText(|| tr("将图层的堆栈顺序后移一层")),
        default: &[DefaultChord::new("CloseBracket", 2)],
    },
    Action {
        id: "View_Prev",
        text: ActionText(|| tr("选择上一个视图")),
        default: &[DefaultChord::new("Tab", 3)],
    },
    Action {
        id: "File_SaveAs",
        text: ActionText(|| tr("另存为 ...")),
        default: &[DefaultChord::new("S", 3)],
    },
    Action {
        id: "Layer_MovOrdToHead",
        text: ActionText(|| tr("将图层的堆栈顺序置为顶层")),
        default: &[DefaultChord::new("OpenBracket", 3)],
    },
    Action {
        id: "Layer_MovOrdToTail",
        text: ActionText(|| tr("将图层的堆栈顺序置为底层")),
        default: &[DefaultChord::new("CloseBracket", 3)],
    },
    Action {
        id: "Layer_NudgeLeft",
        text: ActionText(|| tr("向左移动图层")),
        default: &[
            DefaultChord::new("Left", 4),
            DefaultChord::new("Left", 5),
            DefaultChord::new("Left", 6),
            DefaultChord::new("Left", 7),
        ],
    },
    Action {
        id: "Layer_NudgeUp",
        text: ActionText(|| tr("向上移动图层")),
        default: &[
            DefaultChord::new("Up", 4),
            DefaultChord::new("Up", 5),
            DefaultChord::new("Up", 6),
            DefaultChord::new("Up", 7),
        ],
    },
    Action {
        id: "Layer_NudgeRight",
        text: ActionText(|| tr("向右移动图层")),
        default: &[
            DefaultChord::new("Right", 4),
            DefaultChord::new("Right", 5),
            DefaultChord::new("Right", 6),
            DefaultChord::new("Right", 7),
        ],
    },
    Action {
        id: "Layer_NudgeDown",
        text: ActionText(|| tr("向下移动图层")),
        default: &[
            DefaultChord::new("Down", 4),
            DefaultChord::new("Down", 5),
            DefaultChord::new("Down", 6),
            DefaultChord::new("Down", 7),
        ],
    },
    Action {
        id: "Layer_Fill",
        text: ActionText(|| tr("填充")),
        default: &[DefaultChord::new("Delete", 4)],
    },
    Action {
        id: "Layer_SelectPrev",
        text: ActionText(|| tr("切换到上一个图层")),
        default: &[
            DefaultChord::new("OpenBracket", 4),
            DefaultChord::new("OpenBracket", 5),
        ],
    },
    Action {
        id: "Layer_OpenFolder",
        text: ActionText(|| tr("展开/折叠图层组")),
        default: &[DefaultChord::new("Backslash", 4)],
    },
    Action {
        id: "Layer_SelectNext",
        text: ActionText(|| tr("切换到下一个图层")),
        default: &[
            DefaultChord::new("CloseBracket", 4),
            DefaultChord::new("CloseBracket", 5),
        ],
    },
    Action {
        id: "View_Scale100",
        text: ActionText(|| tr("100% 大小")),
        default: &[DefaultChord::new("0", 6)],
    },
    Action {
        id: "Tool_pencil",
        text: ActionText(|| tr("铅笔")),
        default: &[DefaultChord::new("N", 0)],
    },
    Action {
        id: "Tool_airbrush",
        text: ActionText(|| tr("喷枪")),
        default: &[DefaultChord::new("B", 0)],
    },
    Action {
        id: "Tool_brush",
        text: ActionText(|| tr("画笔")),
        default: &[DefaultChord::new("V", 0)],
    },
    Action {
        id: "Tool_water",
        text: ActionText(|| tr("水彩笔")),
        default: &[DefaultChord::new("C", 0)],
    },
    Action {
        id: "Tool_marker",
        text: ActionText(|| tr("马克笔")),
        default: &[],
    },
    Action {
        id: "Tool_eraser",
        text: ActionText(|| tr("橡皮擦")),
        default: &[DefaultChord::new("E", 0)],
    },
    Action {
        id: "Tool_selpen",
        text: ActionText(|| tr("选区笔")),
        default: &[DefaultChord::new("A", 0)],
    },
    Action {
        id: "Tool_selers",
        text: ActionText(|| tr("选区橡皮")),
        default: &[DefaultChord::new("S", 0)],
    },
    Action {
        id: "Tool_bucket",
        text: ActionText(|| tr("油漆桶")),
        default: &[],
    },
    Action {
        id: "Tool_gradation",
        text: ActionText(|| tr("渐变")),
        default: &[],
    },
    Action {
        id: "Tool_blur",
        text: ActionText(|| tr("模糊")),
        default: &[],
    },
    Action {
        id: "Tool_effpen",
        text: ActionText(|| tr("效果笔")),
        default: &[],
    },
    Action {
        id: "Tool_scatter",
        text: ActionText(|| tr("散布")),
        default: &[],
    },
    Action {
        id: "Tool_smudge",
        text: ActionText(|| tr("涂抹")),
        default: &[],
    },
    Action {
        id: "Layer_ChangeVis",
        text: ActionText(|| tr("更改图层的可见性")),
        default: &[],
    },
    Action {
        id: "Layer_ShowAlone",
        text: ActionText(|| tr("单独显示图层")),
        default: &[],
    },
    Action {
        id: "Layer_Marking",
        text: ActionText(|| tr("将图层组标记为更改可见性的目标")),
        default: &[],
    },
    Action {
        id: "Layer_ChangeVisMarked",
        text: ActionText(|| tr("更改已标记的上级图层组的可见性")),
        default: &[],
    },
    Action {
        id: "Layer_ShowAloneMarked",
        text: ActionText(|| tr("单独显示已标记的上级图层组")),
        default: &[],
    },
    Action {
        id: "View_New",
        text: ActionText(|| tr("新建视图")),
        default: &[],
    },
    Action {
        id: "View_NewFloating",
        text: ActionText(|| tr("新建浮动视图")),
        default: &[],
    },
    Action {
        id: "View_CloseAll",
        text: ActionText(|| tr("关闭所有视图")),
        default: &[],
    },
    Action {
        id: "Window_OpenReferenceImage",
        text: ActionText(|| tr("打开参考图")),
        default: &[],
    },
    Action {
        id: "Tool_rect",
        text: ActionText(|| tr("选择框")),
        default: &[DefaultChord::new("M", 0)],
    },
    Action {
        id: "Tool_lasso",
        text: ActionText(|| tr("套索")),
        default: &[DefaultChord::new("L", 0)],
    },
    Action {
        id: "Tool_wand",
        text: ActionText(|| tr("魔棒")),
        default: &[DefaultChord::new("W", 0)],
    },
    Action {
        id: "Tool_zoom",
        text: ActionText(|| tr("放大视图")),
        default: &[],
    },
    // Stable sumi IDs for the existing tool-set tabs; cycling also reaches
    // imported/custom groups. No extra factory keys displace SAI defaults.
    Action {
        id: "ToolGroup_1",
        text: ActionText(|| tr("工具分组：基本")),
        default: &[],
    },
    Action {
        id: "ToolGroup_2",
        text: ActionText(|| tr("工具分组：二值")),
        default: &[],
    },
    Action {
        id: "ToolGroup_3",
        text: ActionText(|| tr("工具分组：Ver.1")),
        default: &[],
    },
    Action {
        id: "ToolGroup_4",
        text: ActionText(|| tr("工具分组：画具风")),
        default: &[],
    },
    Action {
        id: "ToolGroup_Prev",
        text: ActionText(|| tr("上一个工具分组")),
        default: &[],
    },
    Action {
        id: "ToolGroup_Next",
        text: ActionText(|| tr("下一个工具分组")),
        default: &[],
    },
    Action {
        id: "Brush_IgnoreRuler",
        text: ActionText(|| tr("暂时禁用尺子")),
        default: &[],
    },
    Action {
        id: "Brush_IgnoreSymmt",
        text: ActionText(|| tr("暂时禁用对称尺")),
        default: &[],
    },
    Action {
        id: "Layer_NewSymmetric",
        text: ActionText(|| tr("新建对称尺")),
        default: &[],
    },
    Action {
        id: "Layer_Materialize",
        text: ActionText(|| tr("对称实像转换为实体图形")),
        default: &[],
    },
    Action {
        id: "EffColor_Normal",
        text: ActionText(|| tr("正常")),
        default: &[],
    },
    Action {
        id: "EffColor_Vivid",
        text: ActionText(|| tr("鲜艳")),
        default: &[],
    },
    Action {
        id: "EffColor_Deep",
        text: ActionText(|| tr("深沉")),
        default: &[],
    },
    Action {
        id: "EffColor_Multiply",
        text: ActionText(|| tr("正片叠底")),
        default: &[],
    },
    Action {
        id: "EffColor_Ver1",
        text: ActionText(|| tr("Ver.1风格")),
        default: &[],
    },
    Action {
        id: "Window_ShowCsrInfo",
        text: ActionText(|| tr("显示光标位置信息")),
        default: &[],
    },
    Action {
        id: "Selection_CPs",
        text: ActionText(|| tr("选择选区内的锚点")),
        default: &[],
    },
    Action {
        id: "Selection_Strokes",
        text: ActionText(|| tr("选择与选区重叠的笔画")),
        default: &[],
    },
    Action {
        id: "Selection_DeselAllCPs",
        text: ActionText(|| tr("取消选择所有锚点")),
        default: &[],
    },
    Action {
        id: "Pers_Reset",
        text: ActionText(|| tr("重置透视尺")),
        default: &[],
    },
    Action {
        id: "Ruler_CenVg",
        text: ActionText(|| tr("将旋转轴对准透视尺的绿消失点")),
        default: &[],
    },
    Action {
        id: "Ruler_CenVb",
        text: ActionText(|| tr("将旋转轴对准透视尺的蓝消失点")),
        default: &[],
    },
    Action {
        id: "Ruler_CenVr",
        text: ActionText(|| tr("将旋转轴对准透视尺的红消失点")),
        default: &[],
    },
    Action {
        id: "Pers_FitVg",
        text: ActionText(|| tr("放置到透视尺的绿红轴平面")),
        default: &[],
    },
    Action {
        id: "Pers_FitVb",
        text: ActionText(|| tr("放置到透视尺的蓝红轴平面")),
        default: &[],
    },
    Action {
        id: "Pers_FitVr",
        text: ActionText(|| tr("放置到透视尺的绿蓝轴平面")),
        default: &[],
    },
    Action {
        id: "Layer_NewVp1",
        text: ActionText(|| tr("新建一点透视尺")),
        default: &[],
    },
    Action {
        id: "Layer_NewVp2",
        text: ActionText(|| tr("新建二点透视尺")),
        default: &[],
    },
    Action {
        id: "Layer_NewVp3",
        text: ActionText(|| tr("新建三点透视尺")),
        default: &[],
    },
    Action {
        id: "Layer_NewGrid2",
        text: ActionText(|| tr("新建二点透视网格")),
        default: &[],
    },
    Action {
        id: "Layer_NewGrid3",
        text: ActionText(|| tr("新建三点透视网格")),
        default: &[],
    },
    Action {
        id: "Brush_SnapNone",
        text: ActionText(|| tr("不吸附网格")),
        default: &[],
    },
    Action {
        id: "Brush_SnapLine",
        text: ActionText(|| tr("吸附到网格的格线")),
        default: &[],
    },
    Action {
        id: "Brush_SnapKnot",
        text: ActionText(|| tr("吸附到网格的交点")),
        default: &[],
    },
    Action {
        id: "Brush_LineMode",
        text: ActionText(|| tr("切换为直线绘图模式")),
        default: &[],
    },
    Action {
        id: "Edit_UndoBatch",
        text: ActionText(|| tr("撤销整批")),
        default: &[DefaultChord::new("Z", 6)],
    },
    Action {
        id: "Edit_RedoBatch",
        text: ActionText(|| tr("重做整批")),
        default: &[DefaultChord::new("Y", 6)],
    },
];
