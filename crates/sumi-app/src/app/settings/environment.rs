//! Rendering, scale, processor and directory settings. Row position is part of each widget's ID.

use super::{CpuAssignment, It, It::*, Key, ProcessPriority, Rendering, t};
use crate::i18n::tr;

pub(super) fn items() -> Vec<It> {
    vec![
        H(tr("渲染")),
        R(
            tr("仅 CPU"),
            false,
            0,
            false,
            Some(Key::Rendering(Rendering::Cpu)),
        ),
        R(
            tr("自动"),
            false,
            0,
            false,
            Some(Key::Rendering(Rendering::Auto)),
        ),
        R(
            tr("省电（核显）"),
            false,
            0,
            false,
            Some(Key::Rendering(Rendering::LowPower)),
        ),
        R(
            tr("高性能（独显）"),
            false,
            0,
            false,
            Some(Key::Rendering(Rendering::HighPerformance)),
        ),
        D(tr(
            "GPU 渲染为实验功能，确定后立即生效。实时笔迹使用 CPU；可选的显卡以系统中可用的设备为准。“自动”模式在软件使用过程中同步测试 CPU 与 GPU 的速度，并采用较快者。",
        )),
        H(tr("用户界面缩放")),
        R(
            tr("自动"),
            false,
            0,
            false,
            Some(Key::Scale(t::UiScale::Auto)),
        ),
        R("100%", false, 0, false, Some(Key::Scale(t::UiScale::P100))),
        R("125%", false, 0, false, Some(Key::Scale(t::UiScale::P125))),
        R("150%", false, 0, false, Some(Key::Scale(t::UiScale::P150))),
        R("200%", false, 0, false, Some(Key::Scale(t::UiScale::P200))),
        H(tr("程序响应速度缓慢时的应对")),
        P(
            tr(
                "若出现响应缓慢、笔迹延迟等情况，可尝试更改以下设置。sumi 为每次图像任务创建工作线程，“CPU 分配方式”在确定后从下一次任务起生效。",
            ),
            0,
        ),
        P(tr("CPU 分配方式："), 1),
        R(
            tr("系统空闲时将拥有最快的响应速度 (默认)"),
            true,
            2,
            false,
            Some(Key::Cpu(CpuAssignment::Fastest)),
        ),
        R(
            tr("系统高负载时也不会降低响应速度"),
            false,
            2,
            false,
            Some(Key::Cpu(CpuAssignment::Responsive)),
        ),
        R(
            tr("由系统分配处理器，避开高负载的核心"),
            false,
            2,
            false,
            Some(Key::Cpu(CpuAssignment::System)),
        ),
        Slider(tr("所用 CPU 核心数："), tr("核")),
        P(tr("程序的优先级："), 1),
        R(
            tr("正常 (默认)"),
            true,
            2,
            false,
            Some(Key::Priority(ProcessPriority::Normal)),
        ),
        R(
            tr("高于正常"),
            false,
            2,
            false,
            Some(Key::Priority(ProcessPriority::AboveNormal)),
        ),
        R(
            tr("高"),
            false,
            2,
            false,
            Some(Key::Priority(ProcessPriority::High)),
        ),
        D(tr(
            "确定后立即生效；核心数限制 CPU 图像处理任务，不影响 GPU 渲染。",
        )),
        H(tr("历史记录、恢复数据与缩略图的存储文件夹")),
        P(
            tr("请选择本地磁盘上的文件夹。新位置将于下次启动时启用，现有数据将一并迁移至该位置。"),
            0,
        ),
        Path(tr("当前存储位置："), false),
        Path(tr("新的存储位置："), true),
        D(tr("留空可取消待迁移路径。文件查看器的缩略图缓存在内存中。")),
    ]
}
