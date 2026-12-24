//! Language and interface preferences. Row position is part of each widget's ID.

use super::{It, It::*, Key};
use crate::i18n::tr;

pub(super) fn items() -> Vec<It> {
    vec![
        H(tr("语言")),
        Language,
        D(tr("确定后立即生效。新建图层等的默认名称使用新建时的语言。")),
        H(tr("常规")),
        Cb(
            tr("按 Alt + Space 显示系统菜单"),
            false,
            Some(Key::AltSpaceMenu),
        ),
        D(tr("启用后 Alt + Space 不再用于旋转画布。")),
        Cb(
            tr("禁用通过双击项目打开属性的操作"),
            false,
            Some(Key::NoDouble),
        ),
        Cb(
            tr("显示文件系统路径而非外壳命名空间路径"),
            false,
            Some(Key::FilesystemPaths),
        ),
        D(tr(
            r"路径以“C:\文件夹\文件.sai2”的形式显示，而非“本地磁盘(C:) / 文件夹 / 文件.sai2”的形式。", // i18n: key
        )),
        Cb(
            tr("在关闭“显示所有的操作面板”时仍继续显示分离出去的面板"),
            false,
            Some(Key::KeepFloating),
        ),
        H(tr("文件查看器")),
        Cb(tr("总是使用文件查看器"), true, Some(Key::FileViewer)),
        Cb(
            tr("总是在“打开”里打开最后选择的文件夹"),
            false,
            Some(Key::OpenFolder),
        ),
        Cb(
            tr("总是在“导出”里打开最后选择的文件夹"),
            false,
            Some(Key::ExportFolder),
        ),
        H(tr("图层")),
        Cb(
            tr("图层混合模式采用通用名称，而非 SAI 的特有名称"),
            false,
            Some(Key::CommonNames),
        ),
        D(tr("仅更改名称；SAI 变体保留标记以区分额外模式。")),
        Cb(
            tr("增加相当于启用了透明形状图层的“八个特别的图层混合模式”"),
            false,
            Some(Key::ExtraBlend),
        ),
        D(tr(
            "新增八种图层混合模式：线性加深、线性减淡、线性光、颜色加深、颜色减淡、亮光、实色混合、差值，其效果接近 Photoshop 中启用“透明形状图层”时的对应模式。",
        )),
        D(tr(
            "sumi 提供 26 个基础模式和 6 个额外模式（共 32 个）；已使用的额外模式始终可见。",
        )),
        Cb(
            tr("允许调整不可见的图层"),
            false,
            Some(Key::HiddenAdjustments),
        ),
        D(tr("剪切、移动、变换、栅格化及色调调整均使用此设置。")),
        Cb(
            tr("将剪贴图层向下合并，但不合并剪贴蒙版"),
            false,
            Some(Key::MergeClipping),
        ),
        H(tr("视图")),
        Cb(
            tr("重置视图的显示位置时按窗口大小缩放"),
            false,
            Some(Key::ResetFit),
        ),
        Cb(
            tr("切换鼠标滚轮放大和缩小的方向"),
            false,
            Some(Key::ReverseWheel),
        ),
        Cb(
            tr("将视图的中心作为鼠标滚轮的缩放中心"),
            false,
            Some(Key::WheelCenter),
        ),
        Cb(
            tr("使用和 Ver.1 一样的视图滚动范围"),
            false,
            Some(Key::LegacyScroll),
        ),
        N(
            tr("按窗口大小缩放视图时的页边距最小值："),
            "4",
            "",
            Some(Key::Margin),
        ),
        H(tr("导航器")),
        P(tr("分离时的最大尺寸"), 1),
        N(tr("最大宽度："), "512", "", Some(Key::NavWidth)),
        N(tr("最大高度："), "512", "", Some(Key::NavHeight)),
        D(tr(
            "取值范围为 512～4096。实际显示的像素尺寸随“用户界面缩放”与“屏幕 DPI”而变化。",
        )),
        Cb(
            tr("不操作导航器时隐藏画布位置的参考线"),
            false,
            Some(Key::HideNav),
        ),
        H(tr("画笔工具")),
        Cb(
            tr("手抖修正为 1～15 时，画笔笔画的出入锋与 Ver.1 一致"),
            false,
            Some(Key::Ver1StrokeTaper),
        ),
        D(tr(
            "数位板使用“Windows API”模式时，在视图窗口外抬笔将立即结束笔画。各画笔工具在“其他”中设定的“修正方式”仍然有效。",
        )),
        Cb(
            tr("在手抖修正后的位置显示画笔圆形"),
            false,
            Some(Key::StabilizedCircle),
        ),
        Cb(
            tr("绘画时用实际大小显示画笔的圆形"),
            false,
            Some(Key::ActualCircle),
        ),
        Cb(
            tr("以相对大小用“Ctrl + Alt + 拖动”更改画笔大小"),
            false,
            Some(Key::RelativeSize),
        ),
        D(tr("关闭时从拖动的两端确定直径；开启时沿当前圆形调整半径。")),
    ]
}
