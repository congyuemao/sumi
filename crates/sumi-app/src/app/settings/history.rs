//! History and recovery settings. Row position is part of each widget's ID.

use super::{It, It::*, Key};
use crate::i18n::tr;

pub(super) fn items() -> Vec<It> {
    vec![
        H(tr("历史记录和恢复")),
        N(tr("撤销步数上限："), "", tr("步"), Some(Key::Steps)),
        D(tr("确定后立即应用；降低上限会移除最旧的撤销和重做记录。")),
        N(tr("历史记录内存预算："), "", "MiB", Some(Key::Budget)),
        D(tr(
            "内存预算和磁盘搬迁在下次新建或打开画布时生效；SUMI_HISTORY_MEMORY_MB 环境变量优先。",
        )),
        Cb(
            tr("为未保存的画布保留恢复点和历史记录"),
            true,
            Some(Key::KeepUnsaved),
        ),
        D(tr("自下次新建或打开画布时起生效。")),
        N(
            tr("已关联文件的历史记录保留期限："),
            "",
            tr("天"),
            Some(Key::Days),
        ),
        Cb(
            tr("将历史记录转存至本地磁盘以节省内存"),
            true,
            Some(Key::Spill),
        ),
        D(tr("此项更改自下次新建或打开画布时起生效。")),
        Cb(
            tr("保留未到期的恢复点与历史记录，供程序异常退出后恢复"),
            true,
            Some(Key::KeepHistory),
        ),
        D(tr("此项更改自下次新建或打开画布时起生效。")),
        Cb(
            tr("重新打开 SAI2 文件时恢复保存时保留的历史记录"),
            false,
            Some(Key::Reopen),
        ),
        D(tr("打开 sumi 保存的 SAI2 文件时生效。")),
        N(
            tr("未关联 SAI2 文件的恢复点与历史记录保留期限："),
            "7",
            tr("天"),
            Some(Key::UnsavedDays),
        ),
        D(tr(
            "启动和退出时清理过期记录（活动画布除外）；0 表示永不清理。",
        )),
    ]
}
