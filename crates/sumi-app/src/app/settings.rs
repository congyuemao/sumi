//! 其他 → 设置: SAI 2's settings dialog (1200×900 physical pixels at any
//! interface scale; the content scales). A page list on the left, the page
//! on the right, laid out from spec-dialogs.md §4. sumi implements the
//! supported settings through a draft UiConfig; unsupported options stay greyed.

use eframe::egui::{self, Color32, Id, Rect, Ui, pos2, vec2};

use super::App;
use super::migrate::{MigrationDialog, MigrationOutcome};
use crate::i18n::{LanguageSetting, tr};
use crate::ui::config::{ProcessPriority, Rendering, TabletApi};
use crate::ui::dialog::{self as dlg, Answer, NOTE};
use crate::ui::paint::{self, BoxStyle, px, r};
use crate::ui::theme::{self as t, Metrics};
use crate::ui::widgets;
use sumi_core::parallelism::CpuAssignment;

#[path = "file_viewer.rs"]
pub(super) mod file_viewer;
use file_viewer::{Destination, FileViewer};

const SUB_TITLE: Color32 = Color32::from_rgb(0x44, 0x44, 0x88);

/// The dialog's state while it is open.
pub struct SettingsDialog {
    viewer: Option<Box<FileViewer>>,
    pub(crate) migration: Option<MigrationDialog>,
    pub(crate) page: usize,
    pub(crate) scroll: [f32; 5],
    /// Page heights seen last frame (for the scroll bar).
    total: [f32; 5],
    pub(crate) config: crate::ui::config::UiConfig,
    text: std::collections::HashMap<Id, String>,
}

impl SettingsDialog {
    // Keep the coordinate controls available when legacy WinTab is selected
    // or its current context is still open, as in SAI 2.
    fn legacy_coordinates(&self, current_api: TabletApi, wintab_open: bool) -> bool {
        self.config.tablet_api == TabletApi::WinTabVer1
            || (wintab_open && current_api == TabletApi::WinTabVer1)
    }

    fn new(config: &crate::ui::config::UiConfig) -> Self {
        Self {
            viewer: None,
            page: 0,
            scroll: [0.0; 5],
            total: [0.0; 5],
            config: config.clone(),
            text: Default::default(),
            migration: None,
        }
    }

    /// The first launch (no ui.json yet) offers to inherit an older SAI's
    /// settings when `sai_found`; without one it saves the defaults and
    /// starts with sumi's own tools and built-in assets, asking nothing.
    pub(super) fn on_startup(
        path: &std::path::Path,
        config: &crate::ui::config::UiConfig,
        sai_found: bool,
    ) -> Option<Self> {
        // An unreadable or malformed existing ui.json still belongs to a returning user.
        if std::fs::symlink_metadata(path).err()?.kind() != std::io::ErrorKind::NotFound {
            return None;
        }
        if !sai_found {
            // a failed write only means the next launch checks again
            if let Err(e) = config.save(path) {
                eprintln!("sumi: could not save the default settings: {e}");
            }
            return None;
        }
        let mut settings = Self::new(config);
        settings.migration = Some(MigrationDialog::new(true));
        Some(settings)
    }
}

/// Options sumi acts on.
#[derive(Clone, Copy, PartialEq)]
enum Key {
    TabletApi(TabletApi),
    MinPressure,
    TailEraser,
    Spill,
    KeepHistory,
    KeepUnsaved,
    Reopen,
    SpacePan,
    AltPick,
    SpringTool,
    SpringGroup,
    SpringColor,
    SpringFunction,
    SpringDrag,
    SpringMin,
    RepeatTool,
    RepeatGroup,
    ModifierSuppress,
    MoveDistance,
    PickDistance,
    ZoomDistance,
    Priority(ProcessPriority),
    Cpu(CpuAssignment),
    AltSpaceMenu,
    HiddenAdjustments,
    MergeClipping,
    LegacyScroll,
    Ver1StrokeTaper,
    StabilizedCircle,
    ActualCircle,
    RelativeSize,
    ExtraBlend,
    CommonNames,
    FileViewer,
    FilesystemPaths,
    OpenFolder,
    ExportFolder,
    NavWidth,
    NavHeight,
    NoDouble,
    KeepFloating,
    ReverseWheel,
    WheelCenter,
    ResetFit,
    HideNav,
    Steps,
    Budget,
    Days,
    UnsavedDays,
    Margin,
    Scale(t::UiScale),
    Rendering(Rendering),
}

enum It {
    /// Brown section title.
    H(&'static str),
    /// Indented blue-grey sub-title.
    H2(&'static str),
    /// Black paragraph (indent level).
    P(&'static str, u8),
    /// Explanatory text under the control before it.
    D(&'static str),
    /// Coordinate-mode explanation, dimmed with the legacy tablet controls.
    X(&'static str, u8),
    Cb(&'static str, bool, Option<Key>),
    /// Radio (label, on, indent, bold label, key).
    R(&'static str, bool, u8, bool, Option<Key>),
    /// Number box: label, value, unit after the box, key.
    N(&'static str, &'static str, &'static str, Option<Key>),
    /// The tablet page's 手写笔模式 / 鼠标模式 / 移动速度 row.
    MouseRow,
    /// Worker limit (label, unit).
    Slider(&'static str, &'static str),
    /// The current path or a draft path with a browse button.
    Path(&'static str, bool),
    /// The interface language list.
    Language,
}

use It::*;

fn page_items(page: usize) -> Vec<It> {
    let items = match page {
        0 => vec![
            H(tr("数位板控制 API")),
            P(
                tr(
                    "请选择数位板的控制 API。确定后立即生效。当前使用的 API 和回退原因显示在状态栏。",
                ),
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
        ],
        1 => vec![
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
        ],
        2 => vec![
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
        ],
        3 => vec![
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
                tr(
                    "请选择本地磁盘上的文件夹。新位置将于下次启动时启用，现有数据将一并迁移至该位置。",
                ),
                0,
            ),
            Path(tr("当前存储位置："), false),
            Path(tr("新的存储位置："), true),
            D(tr("留空可取消待迁移路径。文件查看器的缩略图缓存在内存中。")),
        ],
        _ => vec![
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
        ],
    };
    // every row here works now (the greyed ones carried a reason line)
    items
}

/// The focused list box frame.
const LIST_FOCUS: BoxStyle = BoxStyle {
    edge: dlg::FOCUS_EDGE,
    fill: Color32::WHITE,
    inner: Some(dlg::FOCUS_RING),
    c00: Color32::from_rgb(0xd0, 0xdc, 0xee),
    c10: Color32::from_rgb(0x6e, 0x9c, 0xe0),
    c11: Color32::from_rgb(0xb6, 0xcb, 0xea),
};

impl App {
    pub(super) fn file_viewer_open(&self) -> bool {
        self.settings.as_ref().is_some_and(|d| d.viewer.is_some())
    }

    pub(super) fn show_file_viewer(
        &mut self,
        ctx: &egui::Context,
        destination: Destination,
        after_save: Option<super::Pending>,
    ) {
        self.finish_text(true);
        if self.modal_open() || self.busy() {
            if after_save.is_some() {
                self.cancel_pending();
            }
            return;
        }
        if matches!(destination, Destination::Save { .. }) && self.transform.is_some() {
            self.finish_transform(true);
        }
        let mut modal = SettingsDialog::new(&self.ui_cfg);
        modal.viewer = Some(Box::new(FileViewer::for_document(
            ctx,
            self,
            destination,
            after_save,
        )));
        self.settings = Some(modal);
        ctx.request_repaint();
    }

    pub(crate) fn apply_settings(&mut self, mut config: crate::ui::config::UiConfig) {
        self.tablet.configure(
            config.tablet_mouse_mode,
            config.tablet_mouse_speed,
            config.min_pressure,
        );
        sumi_core::parallelism::configure(config.cpu_assignment, config.cpu_cores);
        if let Err(error) = crate::environment::apply_priority(config.process_priority) {
            self.status = error;
            config.process_priority = self.ui_cfg.process_priority;
        }
        if config.language != self.ui_cfg.language {
            crate::i18n::set_lang(config.language.resolve());
        }
        self.ui_cfg = config;
        self.set_document_history_limits();
        if self.auto_fit {
            self.request_fit();
        }
    }

    pub fn open_settings(&mut self) {
        self.settings = Some(SettingsDialog::new(&self.ui_cfg));
    }

    /// Settings → "继承旧版设置…" (the self-test's overflow report).
    pub(crate) fn open_inherit_wizard(&mut self) {
        let mut d = SettingsDialog::new(&self.ui_cfg);
        d.migration = Some(MigrationDialog::new(false));
        self.settings = Some(d);
    }

    pub fn settings_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.settings.take() else {
            return;
        };
        if let Some(viewer) = d.viewer.as_mut() {
            match viewer.show(ctx, self) {
                None => self.settings = Some(d),
                Some(choice) => viewer.finish(self, choice),
            }
            return;
        }
        // Recovery and unsaved-document prompts are drawn above Settings. A
        // key answering one of them must not also advance the import wizard.
        if d.migration.is_some() && (self.recover.is_some() || self.unsaved.is_some()) {
            self.settings = Some(d);
            return;
        }
        if let Some(mut migration) = d.migration.take() {
            match self.migration_dialog(ctx, &mut migration, &mut d.config) {
                MigrationOutcome::Open => d.migration = Some(migration),
                MigrationOutcome::Close if migration.first_run => return,
                MigrationOutcome::Close => {}
            }
            self.settings = Some(d);
            return;
        }
        let m = self.metrics;
        let s = m.scale;
        let q = |v: f32| (v * s).round();
        // 1200×900 physical pixels (smaller on small screens)
        let screen = ctx.content_rect().size();
        let phys = vec2(1200f32.min(screen.x - 16.0), 900f32.min(screen.y - 16.0));
        let size = vec2(
            (phys.x - 2.0 * m.border) / s + 8.0,
            (phys.y - m.title_h - m.border) / s + 28.0,
        );
        let data_dir = self.history_root.display().to_string();
        let answer = dlg::show(
            ctx,
            "sumi-settings",
            tr("设置"),
            size,
            true,
            &m,
            |ui, c| {
                let footer_top = c.max.y - q(38.0);
                // page list
                // SAI's 300 px list, narrower when a large interface scale
                // leaves the page too little room (at most 30 % of the window)
                let list_w = q(300.0).min((c.width() * 0.3).round());
                let list = Rect::from_min_max(
                    pos2(c.min.x + q(3.0), c.min.y + q(3.0)),
                    pos2(c.min.x + q(3.0) + list_w, footer_top),
                );
                paint::sai_box(ui.painter(), list, &LIST_FOCUS);
                let sb = r(
                    list.max.x - 2.0 - m.scroll_w,
                    list.min.y + 2.0,
                    m.scroll_w,
                    list.height() - 4.0,
                );
                widgets::scroll_bar_off(ui.painter(), sb, true);
                for (i, name) in [
                    tr("数位板"),
                    tr("键盘操作"),
                    tr("历史记录和恢复"),
                    tr("环境"),
                    tr("首选项"),
                ]
                .into_iter()
                .enumerate()
                {
                    let row = r(
                        list.min.x + q(4.0),
                        list.min.y + q(4.0) + i as f32 * q(25.0),
                        sb.min.x - q(3.0) - list.min.x - q(4.0),
                        q(23.0),
                    );
                    if i == d.page {
                        paint::fill(ui.painter(), row, t::SEL_EDGE);
                        paint::fill(ui.painter(), row.shrink(1.0), t::SEL_INNER);
                        paint::fill(ui.painter(), row.shrink(2.0), t::SEL_FILL);
                    }
                    paint::text_fit(
                        ui.painter(),
                        list.min.x + q(7.0),
                        row.center().y,
                        row.max.x - q(3.0) - (list.min.x + q(7.0)),
                        name,
                        m.font,
                        t::TEXT,
                    );
                    if ui
                        .interact(
                            row,
                            Id::unique(("sumi-settings-page", i)),
                            egui::Sense::click(),
                        )
                        .clicked()
                    {
                        d.page = i;
                    }
                }
                // the splitter between the columns (fixed in sumi)
                let sx = list.max.x + q(4.0);
                let grip_h = q(16.0);
                let gy = ((list.min.y + list.max.y - grip_h) / 2.0).round();
                px(
                    ui.painter(),
                    sx,
                    list.min.y,
                    1.0,
                    gy - q(3.0) - list.min.y,
                    t::SEPARATOR,
                );
                px(
                    ui.painter(),
                    sx,
                    gy + grip_h + q(3.0),
                    1.0,
                    list.max.y - gy - grip_h - q(3.0),
                    t::SEPARATOR,
                );
                widgets::grip(ui.painter(), pos2(sx + 0.5, gy + grip_h / 2.0), true, &m);
                // the page
                let panel = Rect::from_min_max(
                    pos2(sx + q(4.0), list.min.y),
                    pos2(c.max.x - q(4.0), list.max.y),
                );
                paint::sai_box(
                    ui.painter(),
                    panel,
                    &BoxStyle {
                        fill: t::PANEL,
                        ..paint::SUNKEN
                    },
                );
                let psb = r(
                    panel.max.x - 1.0 - m.scroll_w,
                    panel.min.y + 1.0,
                    m.scroll_w,
                    panel.height() - 2.0,
                );
                let view = Rect::from_min_max(
                    pos2(panel.min.x + 1.0, panel.min.y + 1.0),
                    pos2(psb.min.x, panel.max.y - 1.0),
                );
                let pg = d.page;
                let max_scroll = (d.total[pg] - view.height()).max(0.0);
                if ui
                    .ctx()
                    .pointer_hover_pos()
                    .is_some_and(|p| view.contains(p))
                {
                    let dy = ui.input(|i| i.smooth_scroll_delta.y);
                    d.scroll[pg] = (d.scroll[pg] - dy).clamp(0.0, max_scroll);
                }
                if let Some(v) = widgets::scroll_bar(
                    ui,
                    psb,
                    Id::unique(("sumi-settings-scroll", pg)),
                    true,
                    d.total[pg],
                    view.height(),
                    d.scroll[pg],
                ) {
                    d.scroll[pg] = v;
                }
                d.scroll[pg] = d.scroll[pg].clamp(0.0, max_scroll);
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(view)
                        .id_salt(("sumi-settings-view", pg)),
                );
                child.set_clip_rect(view);
                let top = view.min.y - d.scroll[pg];
                let coordinates =
                    d.legacy_coordinates(self.ui_cfg.tablet_api, self.tablet.active());
                let bottom = page(&mut child, &mut d, coordinates, view, top, &data_dir, &m);
                d.total[pg] = bottom - top + q(12.0);
                // SAI's 128 px, wider for a longer label
                let entry_w = paint::label_column(
                    ui.ctx(),
                    &[tr("继承旧版设置…")],
                    m.font,
                    q(128.0),
                    q(14.0),
                    q(400.0),
                );
                let entry = r(c.min.x + q(8.0), c.max.y - q(27.0), entry_w, q(21.0));
                if dlg::text_button(
                    ui,
                    entry,
                    tr("继承旧版设置…"),
                    true,
                    Id::unique("sumi-open-migration"),
                    &m,
                ) {
                    d.migration = Some(MigrationDialog::new(false));
                }
                dlg::ok_cancel(ui, c, &m)
            },
        );
        match answer {
            Some(Answer::Ok) => {
                if let Some(path) = &d.config.pending_history_directory
                    && let Err(error) = crate::environment::validate_history_directory(path)
                {
                    self.status = error;
                    self.settings = Some(d);
                    return;
                }
                self.apply_settings(d.config);
            }
            Some(Answer::Cancel) => {}
            None => self.settings = Some(d),
        }
    }
}

/// Lay out one page from `top`; returns the bottom of its content.
fn page(
    ui: &mut Ui,
    d: &mut SettingsDialog,
    legacy_coordinates: bool,
    view: Rect,
    top: f32,
    data_dir: &str,
    m: &Metrics,
) -> f32 {
    let pg = d.page;
    let s = m.scale;
    let q = |v: f32| (v * s).round();
    let x0 = view.min.x - 1.0; // the panel's outer left edge
    let right = view.max.x - q(4.0);
    let indent = |n: u8| x0 + q(12.0) + f32::from(n) * q(20.0);
    let mut y = top + q(10.0);
    // left edge of the last control (notes line up with it)
    let mut ctl_x = indent(0);
    let mut first = true;
    let wrap = |x: f32| (right - x).max(q(100.0));
    for (n, it) in page_items(pg).into_iter().enumerate() {
        let id = Id::unique(("sumi-settings-item", pg, n));
        match it {
            H(text) => {
                if !first {
                    y += q(14.0);
                }
                let ly = dlg::section(ui, x0 + q(3.0), right, y, text, m);
                y = ly - 1.0 + q(13.0);
            }
            H2(text) => {
                let x = indent(0) + q(15.0);
                y += q(4.0);
                // wrapped onto up to three lines to the page's width (then
                // "…", full text on hover)
                let line_h = ui
                    .painter()
                    .layout_no_wrap("Ag".into(), paint::font(m.font), SUB_TITLE)
                    .size()
                    .y;
                let gh = paint::text_wrap(
                    ui.painter(),
                    x,
                    y + line_h / 2.0,
                    right - x,
                    text,
                    m.font,
                    SUB_TITLE,
                    paint::WRAP_LINES,
                )
                .y;
                px(
                    ui.painter(),
                    x - q(3.0),
                    (y + gh + q(2.0)).round(),
                    right - x + q(3.0),
                    1.0,
                    t::SEPARATOR,
                );
                y += gh + q(10.0);
            }
            P(text, lvl) | X(text, lvl) => {
                let color = if matches!(it, P(..)) || legacy_coordinates {
                    t::TEXT
                } else {
                    t::TEXT_DISABLED
                };
                let x = if matches!(it, X(..)) {
                    indent(0) + q(15.0)
                } else {
                    indent(lvl)
                };
                let h = dlg::note(ui, pos2(x, y), wrap(x), text, color, m);
                y += h + q(8.0);
            }
            D(text) => {
                // under the control above, lined up with its left edge
                let at = y - q(10.0);
                let h = dlg::note(ui, pos2(ctl_x, at), wrap(ctl_x), text, NOTE, m);
                y = at + h + q(12.0);
            }
            Cb(label, on, key) => {
                let x = indent(0);
                ctl_x = x;
                let id = if key == Some(Key::Ver1StrokeTaper) {
                    Id::unique("settings-ver1-taper")
                } else {
                    id
                };
                let value = match key {
                    Some(Key::TailEraser) => Some(&mut d.config.pen_tail_eraser),
                    Some(Key::Spill) => Some(&mut d.config.history_spill),
                    Some(Key::KeepHistory) => Some(&mut d.config.keep_history),
                    Some(Key::KeepUnsaved) => Some(&mut d.config.keep_unsaved_history),
                    Some(Key::Reopen) => Some(&mut d.config.reopen_history),
                    Some(Key::SpacePan) => Some(&mut d.config.space_pan),
                    Some(Key::AltPick) => Some(&mut d.config.alt_pick),
                    Some(Key::SpringTool) => Some(&mut d.config.spring_tool),
                    Some(Key::SpringGroup) => Some(&mut d.config.spring_group),
                    Some(Key::SpringColor) => Some(&mut d.config.spring_color),
                    Some(Key::SpringFunction) => Some(&mut d.config.spring_function),
                    Some(Key::SpringDrag) => Some(&mut d.config.spring_drag),
                    Some(Key::RepeatTool) => Some(&mut d.config.repeat_tool),
                    Some(Key::RepeatGroup) => Some(&mut d.config.repeat_group),
                    Some(Key::AltSpaceMenu) => Some(&mut d.config.alt_space_system_menu),
                    Some(Key::HiddenAdjustments) => {
                        Some(&mut d.config.allow_hidden_layer_adjustments)
                    }
                    Some(Key::MergeClipping) => Some(&mut d.config.merge_clipping_without_mask),
                    Some(Key::LegacyScroll) => Some(&mut d.config.legacy_scroll_range),
                    Some(Key::Ver1StrokeTaper) => Some(&mut d.config.ver1_stroke_taper),
                    Some(Key::StabilizedCircle) => Some(&mut d.config.stabilized_brush_circle),
                    Some(Key::ActualCircle) => Some(&mut d.config.actual_brush_circle),
                    Some(Key::RelativeSize) => Some(&mut d.config.relative_brush_size),
                    Some(Key::FileViewer) => Some(&mut d.config.use_file_viewer),
                    Some(Key::FilesystemPaths) => Some(&mut d.config.filesystem_paths),
                    Some(Key::OpenFolder) => Some(&mut d.config.remember_open_folder),
                    Some(Key::ExportFolder) => Some(&mut d.config.remember_export_folder),
                    Some(Key::CommonNames) => Some(&mut d.config.common_blend_names),
                    Some(Key::ExtraBlend) => Some(&mut d.config.extra_blend_modes),
                    Some(Key::NoDouble) => Some(&mut d.config.disable_double_click),
                    Some(Key::KeepFloating) => Some(&mut d.config.keep_floating_panels),
                    Some(Key::ReverseWheel) => Some(&mut d.config.reverse_wheel),
                    Some(Key::WheelCenter) => Some(&mut d.config.wheel_center),
                    Some(Key::ResetFit) => Some(&mut d.config.reset_view_fit),
                    Some(Key::HideNav) => Some(&mut d.config.hide_nav_frame),
                    _ => None,
                };
                // a label too long for the page wraps onto up to three lines
                let (resp, size) = widgets::check_box_lines(
                    ui,
                    pos2(x, y),
                    label,
                    value.as_deref().copied().unwrap_or(on),
                    value.is_some(),
                    id,
                    m,
                    right - x,
                    paint::WRAP_LINES,
                );
                if resp.clicked()
                    && let Some(value) = value
                {
                    *value = !*value;
                }
                y += q(27.0).max(size.y + q(12.0));
            }
            R(label, on, lvl, bold, key) => {
                let x = indent(lvl);
                ctl_x = x;
                let enabled = key.is_some();
                let on = if let Some(Key::Scale(scale)) = key {
                    d.config.scale == scale
                } else if let Some(Key::Rendering(rendering)) = key {
                    d.config.rendering == rendering
                } else if let Some(Key::Priority(priority)) = key {
                    d.config.process_priority == priority
                } else if let Some(Key::Cpu(assignment)) = key {
                    d.config.cpu_assignment == assignment
                } else if let Some(Key::TabletApi(api)) = key {
                    d.config.tablet_api == api
                } else {
                    on
                };
                let mut radio_h = 0.0;
                if bold {
                    let (_, w) = dlg::radio(ui, pos2(x, y), "", on, enabled, id, m);
                    let g = ui
                        .painter()
                        .layout_no_wrap(label.into(), paint::font(m.font), t::TEXT);
                    let gh = g.size().y;
                    paint::bold_text(
                        ui.painter(),
                        pos2(x + w, y + (q(17.0) - gh) / 2.0),
                        label,
                        m.font,
                        t::TEXT,
                    );
                } else {
                    let (clicked, size) = dlg::radio_lines(
                        ui,
                        pos2(x, y),
                        label,
                        on,
                        enabled,
                        id,
                        m,
                        right - x,
                        paint::WRAP_LINES,
                    );
                    radio_h = size.y;
                    if clicked && let Some(Key::Scale(scale)) = key {
                        d.config.scale = scale;
                    }
                    if clicked && let Some(Key::Rendering(rendering)) = key {
                        d.config.rendering = rendering;
                    }
                    if clicked && let Some(Key::Priority(priority)) = key {
                        d.config.process_priority = priority;
                    }
                    if clicked && let Some(Key::Cpu(assignment)) = key {
                        d.config.cpu_assignment = assignment;
                    }
                    if clicked && let Some(Key::TabletApi(api)) = key {
                        d.config.tablet_api = api;
                    }
                }
                y += q(25.0).max(radio_h + q(8.0));
            }
            N(label, value, unit, key) => {
                let x = indent(if matches!(key, Some(Key::NavWidth | Key::NavHeight)) {
                    2
                } else {
                    0
                });
                ctl_x = x;
                let h = q(19.0);
                let lw = paint::text_width(ui.ctx(), label, m.font);
                // a label wider than the page wraps; its box then goes under it
                let label_h = paint::text_wrap(
                    ui.painter(),
                    x,
                    y + h / 2.0,
                    right - x,
                    label,
                    m.font,
                    t::TEXT,
                    paint::WRAP_LINES,
                )
                .y;
                let box_w = if key.is_some() { q(104.0) } else { q(54.0) };
                let unit_w = if unit.is_empty() {
                    0.0
                } else {
                    q(4.0) + paint::text_width(ui.ctx(), unit, m.font)
                };
                // the box beside its label, or under it when the page is too
                // narrow for both
                let (bx_x, bx_y) = if x + lw + q(4.0) + box_w + unit_w <= right {
                    (x + lw + q(4.0), y)
                } else {
                    // the first line is centred on the row; the others hang below
                    let line_h = ui
                        .painter()
                        .layout_no_wrap("Ag".into(), paint::font(m.font), t::TEXT)
                        .size()
                        .y;
                    y += h.max(label_h + (h - line_h) / 2.0) + q(4.0);
                    (x + q(20.0), y)
                };
                let bx = r(bx_x, bx_y, box_w, h);
                if let Some(key) = key {
                    let value = match key {
                        Key::MinPressure => d.config.min_pressure as f64 * 100.0,
                        Key::SpringMin => d.config.spring_min_ms as f64,
                        Key::ModifierSuppress => d.config.modifier_suppress_ms as f64,
                        Key::MoveDistance => d.config.move_distance.into(),
                        Key::PickDistance => d.config.pick_distance.into(),
                        Key::ZoomDistance => d.config.zoom_distance.into(),
                        Key::Steps => d.config.history_steps as f64,
                        Key::Budget => d.config.history_memory_mb as f64,
                        Key::Days => d.config.history_days as f64,
                        Key::UnsavedDays => d.config.unsaved_history_days as f64,
                        Key::Margin => d.config.fit_margin as f64,
                        Key::NavWidth => d.config.navigator_max_width as f64,
                        Key::NavHeight => d.config.navigator_max_height as f64,
                        _ => 0.0,
                    };
                    let tid = id.with("text");
                    let focused = ui.memory(|mem| mem.has_focus(tid));
                    let text = d.text.entry(tid).or_default();
                    if !focused {
                        *text = format!("{value:.0}");
                    }
                    let resp = dlg::text_box(ui, bx, tid, text, true, m);
                    if resp.changed()
                        && let Ok(v) = text.trim().trim_end_matches('%').trim().parse::<f64>()
                        && v.is_finite()
                    {
                        match key {
                            Key::MinPressure => {
                                d.config.min_pressure = (v.clamp(0.0, 50.0) / 100.0) as _
                            }
                            Key::SpringMin => d.config.spring_min_ms = v.clamp(0.0, 10000.0) as u32,
                            Key::MoveDistance => d.config.move_distance = v.clamp(0.0, 100.0) as u8,
                            Key::PickDistance => d.config.pick_distance = v.clamp(0.0, 100.0) as u8,
                            Key::ZoomDistance => d.config.zoom_distance = v.clamp(0.0, 100.0) as u8,
                            Key::ModifierSuppress => {
                                d.config.modifier_suppress_ms = v.clamp(0.0, 10000.0) as u32
                            }
                            Key::Steps => d.config.history_steps = (v.clamp(1.0, 100000.0)) as _,
                            Key::Budget => {
                                d.config.history_memory_mb = (v.clamp(1.0, 65536.0)) as _
                            }
                            Key::Days => d.config.history_days = (v.clamp(0.0, 36500.0)) as _,
                            Key::UnsavedDays => {
                                d.config.unsaved_history_days = (v.clamp(0.0, 36500.0)) as _
                            }
                            Key::NavWidth => {
                                d.config.navigator_max_width = v.clamp(512.0, 4096.0) as f32
                            }
                            Key::NavHeight => {
                                d.config.navigator_max_height = v.clamp(512.0, 4096.0) as f32
                            }
                            Key::Margin => d.config.fit_margin = (v.clamp(0.0, 1000.0)) as _,
                            _ => {}
                        }
                    }
                } else {
                    paint::sai_box(
                        ui.painter(),
                        bx,
                        &BoxStyle {
                            edge: Color32::from_gray(0xda),
                            ..paint::SUNKEN
                        },
                    );
                    let vw = paint::text_width(ui.ctx(), value, m.font);
                    paint::text_at(
                        ui.painter(),
                        bx.max.x - q(4.0) - vw,
                        bx.center().y,
                        value,
                        m.font,
                        t::TEXT_DISABLED,
                    );
                }
                if !unit.is_empty() {
                    paint::text_at(
                        ui.painter(),
                        bx.max.x + q(4.0),
                        bx.center().y,
                        unit,
                        m.font,
                        t::TEXT,
                    );
                }
                y += q(27.0);
            }
            MouseRow => {
                let x = indent(0) + q(15.0);
                let (pen, w1) = dlg::radio(
                    ui,
                    pos2(x, y),
                    tr("手写笔模式"),
                    !d.config.tablet_mouse_mode,
                    legacy_coordinates,
                    id.with(1),
                    m,
                );
                let x2 = x + w1 + q(9.0);
                let (mouse, w2) = dlg::radio(
                    ui,
                    pos2(x2, y),
                    tr("鼠标模式"),
                    d.config.tablet_mouse_mode,
                    legacy_coordinates,
                    id.with(2),
                    m,
                );
                if pen || mouse {
                    d.config.tablet_mouse_mode = mouse;
                }
                let speed_enabled = legacy_coordinates && d.config.tablet_mouse_mode;
                let x3 = x2 + w2 + q(18.0);
                let lw = paint::text_width(ui.ctx(), tr("移动速度："), m.font);
                paint::text_at(
                    ui.painter(),
                    x3,
                    y + q(17.0) / 2.0,
                    tr("移动速度："),
                    m.font,
                    if speed_enabled {
                        t::TEXT
                    } else {
                        t::TEXT_DISABLED
                    },
                );
                let speed = d.config.tablet_mouse_speed.clamp(20, 200);
                if let Some(fraction) = widgets::value_bar(
                    ui,
                    r(x3 + lw + q(4.0), y - 1.0, q(184.0), q(19.0)),
                    id.with(3),
                    f32::from(speed - 20) / 180.0,
                    &format!("{speed}%"),
                    speed_enabled,
                    m,
                ) {
                    d.config.tablet_mouse_speed = (20.0 + fraction * 180.0).round() as u16;
                }
                y += q(27.0);
            }
            Language => {
                let choices: Vec<LanguageSetting> = LanguageSetting::choices().collect();
                let items: Vec<widgets::DropItem> = choices
                    .iter()
                    .map(|c| widgets::DropItem::Text(c.label().into()))
                    .collect();
                let selected = choices.iter().position(|&c| c == d.config.language);
                let rect = r(indent(0), y, q(220.0), q(19.0));
                ctl_x = rect.min.x;
                if let Some(i) = widgets::combo(
                    ui,
                    rect,
                    id,
                    d.config.language.label(),
                    &items,
                    selected,
                    true,
                    m,
                ) && let Some(&choice) = choices.get(i)
                {
                    d.config.language = choice;
                }
                y += q(27.0);
            }
            Slider(label, unit) => {
                let x = indent(2);
                let lw = paint::text_width(ui.ctx(), label, m.font);
                // SAI 2 enables and applies the core count only when the system
                // assigns the processors.
                let enabled = d.config.cpu_assignment == CpuAssignment::System;
                let color = if enabled { t::TEXT } else { t::TEXT_DISABLED };
                paint::text_at(ui.painter(), x, y + q(19.0) / 2.0, label, m.font, color);
                let cores = sumi_core::parallelism::available();
                let selected = if d.config.cpu_cores == 0 {
                    cores
                } else {
                    d.config.cpu_cores.min(cores)
                };
                let bar = r(x + lw + q(4.0), y, q(260.0), q(19.0));
                if let Some(fraction) = widgets::value_bar(
                    ui,
                    bar,
                    id,
                    selected as f32 / cores as f32,
                    &format!("{selected} / {cores}"),
                    enabled,
                    m,
                ) {
                    d.config.cpu_cores =
                        ((fraction * cores as f32).round() as usize).clamp(1, cores);
                }
                paint::text_at(
                    ui.painter(),
                    bar.max.x + q(4.0),
                    bar.center().y,
                    unit,
                    m.font,
                    color,
                );
                y += q(27.0);
            }
            Path(label, browse) => {
                let x = indent(1);
                let h = q(21.0);
                // the wider of the two labels (they line up their boxes)
                let lw = paint::text_width(ui.ctx(), tr("当前存储位置："), m.font)
                    .max(paint::text_width(ui.ctx(), tr("新的存储位置："), m.font));
                paint::text_at(ui.painter(), x, y + h / 2.0, label, m.font, t::TEXT);
                let bx = r(x + lw + q(4.0), y, q(430.0), h);
                if browse {
                    let text = d.text.entry(id).or_insert_with(|| {
                        d.config
                            .pending_history_directory
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default()
                    });
                    if dlg::text_box(ui, bx, id, text, false, m).changed() {
                        d.config.pending_history_directory = (!text.trim().is_empty())
                            .then(|| std::path::PathBuf::from(text.trim()));
                    }
                    let button = r(bx.max.x + q(4.0), y, q(24.0), h);
                    if dlg::text_button(ui, button, "…", true, id.with("browse"), m) {
                        let mut picker =
                            rfd::FileDialog::new().set_title(tr("选择历史记录存储位置"));
                        if let Some(path) = &d.config.pending_history_directory {
                            picker = picker.set_directory(path);
                        }
                        if let Some(path) = picker.pick_folder() {
                            *text = path.display().to_string();
                            d.config.pending_history_directory = Some(path);
                        }
                    }
                    y += q(30.0);
                    continue;
                }
                paint::sai_box(
                    ui.painter(),
                    bx,
                    &BoxStyle {
                        fill: Color32::from_gray(0xf0),
                        ..paint::SUNKEN
                    },
                );
                let clip = ui.painter().with_clip_rect(bx.shrink(2.0).intersect(view));
                paint::text_at(
                    &clip,
                    bx.min.x + q(4.0),
                    bx.center().y,
                    data_dir,
                    m.font,
                    t::TEXT,
                );
                y += q(30.0);
            }
        }
        first = false;
    }
    y
}

#[cfg(test)]
mod migration_tests {
    use super::*;
    use crate::ui::config::UiConfig;
    use std::fs;

    #[test]
    fn coordinate_controls_follow_draft_and_live_legacy_context() {
        use TabletApi::{WinTab, WinTabVer1, WindowsInk};
        let mut dialog = SettingsDialog::new(&UiConfig::default());
        for draft in [WinTab, WindowsInk, WinTabVer1] {
            dialog.config.tablet_api = draft;
            assert_eq!(
                dialog.legacy_coordinates(WindowsInk, false),
                draft == WinTabVer1
            );
            assert_eq!(dialog.legacy_coordinates(WinTab, true), draft == WinTabVer1);
            assert_eq!(
                dialog.legacy_coordinates(WinTabVer1, false),
                draft == WinTabVer1
            );
            assert!(dialog.legacy_coordinates(WinTabVer1, true));
        }
    }

    #[test]
    fn only_a_missing_ui_file_prompts_on_startup() {
        let root =
            std::env::temp_dir().join(format!("sumi-migration-startup-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("ui.json");
        let cfg = UiConfig::default();
        let prompt = SettingsDialog::on_startup(&path, &cfg, true).unwrap();
        assert!(prompt.migration.unwrap().first_run);
        assert!(!path.exists());
        cfg.save(&path).unwrap();
        assert!(SettingsDialog::on_startup(&path, &cfg, true).is_none());
        fs::write(&path, b"{broken").unwrap();
        assert!(SettingsDialog::on_startup(&path, &cfg, true).is_none());
        // without an older SAI: no prompt, the defaults are saved
        fs::remove_file(&path).unwrap();
        assert!(SettingsDialog::on_startup(&path, &cfg, false).is_none());
        assert_eq!(UiConfig::load(&path), cfg);
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn ver1_operations_only_change_sais_six_preferences() {
        let mut cfg = UiConfig {
            spring_tool: false,
            spring_min_ms: 700,
            modifier_suppress_ms: 0,
            reverse_wheel: false,
            legacy_scroll_range: false,
            ver1_stroke_taper: false,
            show_rgb: false,
            ..Default::default()
        };
        let expected = UiConfig {
            spring_tool: true,
            spring_min_ms: 250,
            modifier_suppress_ms: 300,
            reverse_wheel: true,
            legacy_scroll_range: true,
            ver1_stroke_taper: true,
            ..cfg.clone()
        };
        cfg.restore_ver1_operations();
        assert_eq!(cfg, expected);
    }
}
