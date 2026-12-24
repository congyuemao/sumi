//! Keyboard and drag settings. Row position is part of each widget's ID.

use super::{It, It::*, Key};
use crate::i18n::tr;

pub(super) fn items() -> Vec<It> {
    vec![
        H(tr("画布修饰键（sumi）")),
        Cb(
            tr("按住 Space 拖动画布；Alt + Space 旋转"),
            true,
            Some(Key::SpacePan),
        ),
        Cb(tr("按住 Alt 临时拾取颜色"), true, Some(Key::AltPick)),
        H(tr("工具和功能的快捷键变换操作")),
        P(
            tr("按住工具或功能的快捷键期间，临时切换至该工具或功能；松开后恢复原先的状态。"),
            0,
        ),
        Cb(
            tr("启用选择工具的快捷键变换操作"),
            false,
            Some(Key::SpringTool),
        ),
        Cb(
            tr("启用选择工具分组的快捷键变换操作"),
            false,
            Some(Key::SpringGroup),
        ),
        Cb(
            tr("启用替换绘图色的快捷键变换操作"),
            false,
            Some(Key::SpringColor),
        ),
        Cb(
            tr("启用部分功能的快捷键变换操作"),
            false,
            Some(Key::SpringFunction),
        ),
        D(tr("水平翻转视图、禁用尺子模式及绘制直线时均使用此设置。")),
        Cb(
            tr("按住快捷键时开始拖动即判定为变换操作"),
            false,
            Some(Key::SpringDrag),
        ),
        N(
            tr("判断为变换操作的最短按键时间："),
            "250",
            tr("毫秒"),
            Some(Key::SpringMin),
        ),
        H(tr("工具及工具分组快捷键的切换操作")),
        Cb(
            tr("重复按相同的快捷键可返回到原来的工具"),
            false,
            Some(Key::RepeatTool),
        ),
        Cb(
            tr("再次按下同一快捷键时返回先前的工具分组"),
            false,
            Some(Key::RepeatGroup),
        ),
        H(tr("拖动生效距离")),
        N(tr("移动："), "", "px", Some(Key::MoveDistance)),
        N(tr("选择并移动："), "", "px", Some(Key::PickDistance)),
        N(tr("放大视图："), "", "px", Some(Key::ZoomDistance)),
        H(tr("抑制工具的意外操作")),
        N(
            tr("快捷键按下后忽略拖动修饰键的时长："),
            "300",
            tr("毫秒"),
            Some(Key::ModifierSuppress),
        ),
        D(tr(
            "使用 Ctrl + Z 撤销后，若在 Ctrl 键尚未松开时开始绘画，该操作可能被判定为移动图层。此延迟用于防止此类误操作。",
        )),
    ]
}
