//! Tablet settings. Row position is part of each widget's ID.

use super::{It, It::*, Key, TabletApi};
use crate::i18n::tr;

pub(super) fn items() -> Vec<It> {
    let mut items = if cfg!(windows) {
        api_choice()
    } else {
        vec![
            H(tr("数位板控制 API")),
            P(
                tr("Linux 版自动使用 XInput 2 读取笔压，无需选择。状态栏会显示是否检测到数位板。"),
                0,
            ),
        ]
    };
    items.extend(pen_items());
    items
}

fn api_choice() -> Vec<It> {
    vec![
        H(tr("数位板控制 API")),
        P(
            tr("请选择数位板的控制 API。确定后立即生效。当前使用的 API 和回退原因显示在状态栏。"),
            0,
        ),
        R(
            tr("使用 WinTab API"),
            false,
            0,
            false,
            Some(Key::TabletApi(TabletApi::WinTab)),
        ),
        D(tr(
            "主窗口使用 WinTab 数据包中的坐标、笔压和笔尖方位。驱动不可用时自动切换到 Windows Ink。",
        )),
        R(
            tr("使用和 Ver.1 一样方式的 WinTab API"),
            false,
            0,
            false,
            Some(Key::TabletApi(TabletApi::WinTabVer1)),
        ),
        H2(tr("坐标控制模式 (WACOM 数位板主用)")),
        X(
            tr("Ver.1 方式下，手写笔模式按板面位置定位，鼠标模式从当前光标位置开始相对移动。"),
            1,
        ),
        MouseRow,
        R(
            tr("使用 Windows API (Windows Vista 或更高版本)"),
            true,
            0,
            false,
            Some(Key::TabletApi(TabletApi::WindowsInk)),
        ),
        D(tr("默认使用 Windows Ink（WM_POINTER）笔压。")),
    ]
}

fn pen_items() -> Vec<It> {
    vec![
        H(tr("绘制的最小笔压")),
        N(tr("最小笔压："), "", "%", Some(Key::MinPressure)),
        D(tr(
            "笔压过于灵敏时，适当调高此值可降低灵敏度。低于此笔压时不绘制，高于此笔压的部分拉伸至完整范围。",
        )),
        H(tr("笔尾（sumi）")),
        Cb(
            tr("使用笔尾时临时切换到橡皮擦"),
            true,
            Some(Key::TailEraser),
        ),
        D(tr("笔尖再次接触数位板时换回原来的工具。")),
    ]
}
