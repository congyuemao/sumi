use sumi_core::persgrid::Axis;
use sumi_core::ruler::Kind as RulerKind;
use sumi_core::{Document, Layer};

use super::{Act, Show};
use crate::app::App;
use crate::app::filters::FilterKind;
use crate::i18n::tr;
use crate::ui::config::{HsvMode, SwatchSize, UiConfig, recent_label};
use crate::ui::menu::{Entry, Menu};
use crate::ui::theme::UiScale;

fn off(label: &str) -> Entry<Act> {
    Entry::item(label, "", false, Act::None)
}

fn check(label: &str, key: &'static str, on: bool, act: Act) -> Entry<Act> {
    Entry::check(label, key, on, true, act)
}

impl App {
    pub fn menus(&self) -> Vec<Menu<Act>> {
        let doc = self.doc.editor.document();
        let background_mode = doc.canvas_background().mode;
        let paper = |label, mode| {
            Entry::radio(
                label,
                background_mode == mode,
                true,
                Act::CanvasBackground(mode),
            )
        };
        let has_sel = self.has_selection();
        let active = doc.layer(self.doc.active_layer).ok();
        let is_raster = active.is_some_and(|l| l.is_raster());
        let is_vector_layer = active.is_some_and(|l| l.linework.is_some());
        let c = &self.ui_cfg;
        let mut recent: Vec<Entry<Act>> = if c.recent.is_empty() {
            vec![off(tr("（无）"))]
        } else {
            c.recent
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let n = i + 1;
                    let label = if n < 10 {
                        format!("&{n} {}", recent_label(p))
                    } else {
                        format!("1&0 {}", recent_label(p))
                    };
                    Entry::item(label, "", true, Act::Recent(i)).tooltip(p.display().to_string())
                })
                .collect()
        };
        recent.push(Entry::Sep);
        recent.push(Entry::item(
            tr("清除列表(&C)"),
            "",
            !c.recent.is_empty(),
            Act::ClearRecent,
        ));
        let file = Self::file_menu(c, recent);
        let edit = self.edit_menu(is_raster);
        let image = Self::image_menu(doc, has_sel, paper);
        let layer = Self::layer_menu(
            doc,
            active,
            is_raster,
            is_vector_layer,
            !self.selected_symmetric_paths().is_empty(),
            tr,
        );
        let select = self.select_menu(has_sel, is_vector_layer);
        let ruler = self.ruler_menu();
        let filter = Self::filter_menu();
        let view = self.view_menu();
        let window = self.window_menu(c);
        let other = Self::other_menu(c, active);
        let mut menus = vec![
            file, edit, image, layer, select, ruler, filter, view, window, other,
        ];
        if self.mcp_running() {
            fn disable(entries: &mut [Entry<Act>]) {
                for entry in entries {
                    match entry {
                        Entry::Item {
                            enabled, action, ..
                        } => *enabled &= action.allowed_during_mcp(),
                        Entry::Sub { entries, .. } => disable(entries),
                        Entry::Sep => {}
                    }
                }
            }
            for menu in &mut menus {
                disable(&mut menu.entries);
            }
        }
        menus
    }

    fn file_menu(c: &UiConfig, recent: Vec<Entry<Act>>) -> Menu<Act> {
        Menu {
            title: tr("文件(&F)"),
            entries: vec![
                Entry::item(tr("新建(&N) ..."), "Ctrl+N", true, Act::New),
                Entry::item(tr("打开(&O) ..."), "Ctrl+O", true, Act::Open),
                Entry::item(
                    tr("从剪贴板创建画布(&B)"),
                    "Ctrl+B",
                    true,
                    Act::FromClipboard,
                ),
                Entry::sub(tr("最近使用的文件(&T)"), recent),
                Entry::Sep,
                Entry::item(tr("保存(&S) ..."), "Ctrl+S", true, Act::Save),
                Entry::item(tr("另存为(&A) ..."), "Shift+Ctrl+S", true, Act::SaveAs),
                Entry::sub(
                    tr("导出(&E)"),
                    vec![
                        Entry::item(".sai2 (SAI Ver.2)", "", true, Act::ExportSai2),
                        Entry::item(".psd (Photoshop)", "", true, Act::ExportPsd(false)),
                        Entry::item(".psb (Photoshop)", "", true, Act::ExportPsd(true)),
                        Entry::item(
                            ".bmp (Bitmap)",
                            "",
                            true,
                            Act::ExportBitmap(sumi_format::BitmapFormat::Bmp),
                        ),
                        Entry::item(".jpg (JPEG)", "", true, Act::ExportJpeg),
                        Entry::item(".png (PNG)", "", true, Act::ExportPng),
                        Entry::item(
                            ".tga (TARGA)",
                            "",
                            true,
                            Act::ExportBitmap(sumi_format::BitmapFormat::Tga),
                        ),
                    ],
                ),
                Entry::Sep,
                check(
                    tr("总是使用文件查看器(&V)"),
                    "",
                    c.use_file_viewer,
                    Act::ToggleFileViewer,
                ),
                Entry::Sep,
                Entry::item(
                    tr("在文件查看器中打开(&F) ..."),
                    "",
                    true,
                    Act::OpenInViewer,
                ),
                Entry::item(
                    tr("在文件查看器中保存(&L) ..."),
                    "",
                    true,
                    Act::SaveInViewer,
                ),
                Entry::Sep,
                Entry::item(tr("恢复文件(&R) ..."), "", true, Act::Recover),
                Entry::Sep,
                Entry::item(tr("关闭(&C)"), "", true, Act::CloseFile),
                Entry::Sep,
                Entry::item(tr("退出(&X)"), "", true, Act::Exit),
            ],
        }
    }

    fn edit_menu(&self, is_raster: bool) -> Menu<Act> {
        let has_steps = self.doc.editor.undo_label().is_some() || self.doc.transform.is_some();
        Menu {
            title: tr("编辑(&E)"),
            entries: vec![
                Entry::item(tr("还原(&U)"), "Ctrl+Z", self.can_undo(), Act::Undo),
                Entry::item(tr("撤销整批"), "Ctrl+Alt+Z", has_steps, Act::UndoBatch),
                Entry::item(
                    tr("重做整批"),
                    "Ctrl+Alt+Y",
                    self.doc.editor.can_redo(),
                    Act::RedoBatch,
                ),
                Entry::item(
                    tr("重做(&R)"),
                    "Ctrl+Y",
                    self.doc.editor.redo_label().is_some(),
                    Act::Redo,
                ),
                Entry::Sep,
                Entry::item(tr("剪切(&T)"), "Ctrl+X", is_raster, Act::Cut),
                Entry::item(tr("拷贝(&C)"), "Ctrl+C", is_raster, Act::Copy),
                Entry::item(tr("粘贴(&P)"), "Ctrl+V", true, Act::Paste),
                Entry::Sep,
                off(tr("拷贝选区(&S)")),
                Entry::item(tr("粘贴(不取消选区)(&W)"), "", true, Act::PasteKeep),
                Entry::Sep,
                Entry::item(tr("全选(&A)"), "Ctrl+A", true, Act::SelectAll),
            ],
        }
    }

    fn image_menu(
        doc: &Document,
        has_sel: bool,
        paper: impl Fn(&'static str, u8) -> Entry<Act>,
    ) -> Menu<Act> {
        Menu {
            title: tr("图像(&C)"),
            entries: vec![
                Entry::item(tr("图像大小(&R) ..."), "", true, Act::ImageSize),
                Entry::item(tr("画布大小(&S) ..."), "", true, Act::CanvasSize),
                Entry::Sep,
                Entry::item(tr("裁剪(&T)"), "", has_sel, Act::TrimCanvas),
                Entry::Sep,
                Entry::item(tr("水平翻转画布(&H)"), "", true, Act::FlipCanvas(true)),
                Entry::item(tr("垂直翻转画布(&V)"), "", true, Act::FlipCanvas(false)),
                Entry::item(
                    tr("逆时针旋转画布 90 度(&W)"),
                    "",
                    true,
                    Act::RotateCanvas(false),
                ),
                Entry::item(
                    tr("顺时针旋转画布 90 度(&G)"),
                    "",
                    true,
                    Act::RotateCanvas(true),
                ),
                Entry::Sep,
                Entry::sub(
                    tr("画布背景(&B)"),
                    vec![
                        paper(tr("白"), 0x01),
                        paper(tr("黑"), 0x11),
                        paper(tr("指定色"), 0x21),
                        paper(tr("透明(明亮格子)"), 0x00),
                        paper(tr("透明(深色格子)"), 0x10),
                        paper(tr("透明(白)"), 0x20),
                        paper(tr("透明(黑)"), 0x30),
                        paper(tr("透明(指定色)"), 0x40),
                        Entry::Sep,
                        Entry::item(tr("指定背景色 ..."), "", true, Act::EditCanvasColor),
                    ],
                ),
                Entry::sub(
                    tr("特殊效果的显色(&E)"),
                    [
                        (tr("正常"), sumi_core::EffectColor::Normal),
                        (tr("鲜艳"), sumi_core::EffectColor::Vivid),
                        (tr("深沉"), sumi_core::EffectColor::Deep),
                        (tr("正片叠底"), sumi_core::EffectColor::Multiply),
                        (tr("Ver.1风格"), sumi_core::EffectColor::Ver1),
                    ]
                    .into_iter()
                    .map(|(label, color)| {
                        Entry::radio(
                            label,
                            doc.effect_color == color,
                            true,
                            Act::EffectColor(color),
                        )
                    })
                    .collect(),
                ),
            ],
        }
    }

    fn layer_menu(
        doc: &Document,
        active: Option<&Layer>,
        is_raster: bool,
        is_vector_layer: bool,
        has_symmetric_paths: bool,
        tr: impl Fn(&'static str) -> &'static str,
    ) -> Menu<Act> {
        let deletable = active.is_some_and(|l| {
            let inside = l.walk().iter().filter(|l| l.is_raster()).count();
            !(inside > 0 && doc.raster_count() == inside)
        });
        Menu {
            title: tr("图层(&L)"),
            entries: vec![
                Entry::item(tr("新建彩色图层(&N)"), "", true, Act::NewLayer),
                Entry::item(tr("新建钢笔图层(&I)"), "", true, Act::NewPenLayer),
                Entry::item(tr("新建图层组(&F)"), "", true, Act::NewFolder),
                Entry::item(tr("新建一点透视尺"), "", true, Act::NewPerspectiveRuler(1)),
                Entry::item(tr("新建二点透视尺"), "", true, Act::NewPerspectiveRuler(2)),
                Entry::item(tr("新建三点透视尺"), "", true, Act::NewPerspectiveRuler(3)),
                Entry::item(tr("新建二点透视网格"), "", true, Act::NewGrid(2)),
                Entry::item(tr("新建三点透视网格"), "", true, Act::NewGrid(3)),
                Entry::item(tr("新建对称尺"), "", true, Act::NewSymmetryRuler),
                Entry::item(
                    tr("复制图层(&C)"),
                    "",
                    active.is_some(),
                    Act::DuplicateLayer,
                ),
                Entry::Sep,
                Entry::item(tr("删除图层(&D)"), "", deletable, Act::DeleteLayer),
                Entry::item(tr("清除图层(&E)"), "Delete", is_raster, Act::ClearLayer),
                Entry::Sep,
                Entry::item(tr("向下转写(&R)"), "F", is_raster, Act::TransferDown),
                Entry::item(tr("合并图层(&M)"), "Ctrl+E", is_raster, Act::MergeDown),
                Entry::item(tr("合并可见图层(&V)"), "", true, Act::MergeVisible),
                Entry::item(tr("拼合图像(&A)"), "", true, Act::Flatten),
                Entry::Sep,
                Entry::item(tr("填充(&L)"), "Alt+Delete", is_raster, Act::Fill),
                Entry::item(
                    tr("描边(&U) ..."),
                    "",
                    is_raster,
                    Act::Filter(FilterKind::Outline),
                ),
                Entry::item(
                    tr("亮度转换到不透明度(&O)"),
                    "",
                    is_raster,
                    Act::LuminanceToOpacity,
                ),
                Entry::item(tr("栅格化(&Z)"), "", is_vector_layer, Act::Rasterize),
                Entry::item(
                    tr("对称实像转换为实体图形(&Y)"),
                    "",
                    has_symmetric_paths,
                    Act::MaterializeSymmetry,
                ),
                Entry::Sep,
                Entry::item(tr("自由变换(&T)"), "Ctrl+T", true, Act::FreeTransform),
                Entry::Sep,
                Entry::item(tr("水平翻转图层(&H)"), "", true, Act::FlipLayer(true)),
                Entry::item(tr("垂直翻转图层(&B)"), "", true, Act::FlipLayer(false)),
                Entry::item(
                    tr("逆时针旋转图层 90 度(&W)"),
                    "",
                    true,
                    Act::RotateLayer(false),
                ),
                Entry::item(
                    tr("顺时针旋转图层 90 度(&G)"),
                    "",
                    true,
                    Act::RotateLayer(true),
                ),
                Entry::Sep,
                Entry::item(
                    tr("图层属性(&P) ..."),
                    "",
                    active.is_some(),
                    Act::LayerProps,
                ),
            ],
        }
    }

    fn select_menu(&self, has_sel: bool, is_vector_layer: bool) -> Menu<Act> {
        Menu {
            title: tr("选择(&S)"),
            entries: vec![
                Entry::item(tr("取消选择(&D)"), "Ctrl+D", has_sel, Act::Deselect),
                Entry::item(tr("反选(&I)"), "", true, Act::InvertSelection),
                Entry::Sep,
                check(
                    tr("显示选区边缘(&H)"),
                    "Ctrl+H",
                    self.show_selection,
                    Act::ShowSelectionEdge,
                ),
                Entry::Sep,
                Entry::item(tr("扩展选区(&L) ..."), "", has_sel, Act::GrowDialog(true)),
                Entry::item(tr("收缩选区(&O) ..."), "", has_sel, Act::GrowDialog(false)),
                Entry::item(tr("扩展选区 1 像素(&X)"), "", has_sel, Act::GrowOne(true)),
                Entry::item(tr("收缩选区 1 像素(&R)"), "", has_sel, Act::GrowOne(false)),
                // not in SAI
                Entry::item(
                    tr("羽化选区（sumi）(&F) ..."),
                    "",
                    has_sel,
                    Act::FeatherDialog,
                ),
                Entry::Sep,
                Entry::item(
                    tr("选择选区内的锚点(&P)"),
                    "",
                    has_sel && is_vector_layer,
                    Act::SelectPen(false),
                ),
                Entry::item(
                    tr("选择与选区重叠的笔画(&T)"),
                    "",
                    has_sel && is_vector_layer,
                    Act::SelectPen(true),
                ),
                Entry::Sep,
                Entry::item(
                    tr("取消选择所有锚点(&E)"),
                    "",
                    is_vector_layer && self.has_pen_selection(),
                    Act::ClearPenSelection,
                ),
                Entry::Sep,
                Entry::item(tr("全选(&A)"), "Ctrl+A", true, Act::SelectAll),
            ],
        }
    }

    fn ruler_menu(&self) -> Menu<Act> {
        let r = &self.doc.ruler;
        let kind =
            |label: &str, k: RulerKind| Entry::radio(label, r.kind == k, true, Act::RulerKind(k));
        let acting_grid = self.acting_grid();
        let grid_snap = acting_grid.map(|(_, g)| g.snap[0]);
        let movable = acting_grid.filter(|(layer, _)| self.grid_editable(*layer) && !self.busy());
        let grid_moves = [
            (
                Axis::Green,
                [tr("沿着绿轴后移透视网格"), tr("沿着绿轴前移透视网格")],
            ),
            (
                Axis::Blue,
                [tr("沿着蓝轴后移透视网格"), tr("沿着蓝轴前移透视网格")],
            ),
            (
                Axis::Red,
                [tr("沿着红轴后移透视网格"), tr("沿着红轴前移透视网格")],
            ),
        ]
        .into_iter()
        .flat_map(|(axis, [far_label, near_label])| {
            let enabled = movable.is_some_and(|(_, g)| axis != Axis::Red || g.points == 3);
            [(true, far_label), (false, near_label)]
                .map(|(far, label)| Entry::item(label, "", enabled, Act::GridShift(axis, far)))
        })
        .collect();
        Menu {
            title: tr("尺子(&R)"),
            entries: vec![
                check(tr("显示尺子(&H)"), "Ctrl+R", r.visible, Act::ToggleRuler),
                Entry::Sep,
                kind(tr("直线(&S)"), RulerKind::Straight),
                kind(tr("椭圆(&E)"), RulerKind::Ellipse),
                kind(tr("平行线(&P)"), RulerKind::Parallel),
                kind(tr("同心圆(&C)"), RulerKind::Concentric),
                kind(tr("集中线(&V)"), RulerKind::Radial),
                Entry::Sep,
                check(tr("暂时禁用尺子(&D)"), "", r.ignore, Act::IgnoreRuler),
                Entry::check(
                    tr("固定旋转轴(&L)"),
                    "",
                    r.lock_pivot,
                    matches!(r.kind, RulerKind::Straight | RulerKind::Parallel),
                    Act::LockPivot,
                ),
                Entry::item(tr("重置尺子(&R)"), "", r.visible, Act::ResetRuler),
                Entry::Sep,
                Entry::sub(tr("移动透视网格"), grid_moves),
                Entry::radio(
                    tr("不吸附网格"),
                    grid_snap == Some(0),
                    grid_snap.is_some(),
                    Act::GridSnap(0),
                ),
                Entry::radio(
                    tr("吸附到网格的格线"),
                    grid_snap == Some(1),
                    grid_snap.is_some(),
                    Act::GridSnap(1),
                ),
                Entry::radio(
                    tr("吸附到网格的交点"),
                    grid_snap == Some(2),
                    grid_snap.is_some(),
                    Act::GridSnap(2),
                ),
                Entry::Sep,
                check(
                    tr("暂时禁用对称尺"),
                    "",
                    self.ignore_symmetry,
                    Act::IgnoreSymmetry,
                ),
            ],
        }
    }

    fn filter_menu() -> Menu<Act> {
        Menu {
            title: tr("滤镜(&T)"),
            entries: vec![
                Entry::sub(
                    tr("色调调整"),
                    vec![
                        Entry::item(
                            tr("色相/饱和度 ..."),
                            "Ctrl+U",
                            true,
                            Act::Filter(FilterKind::HueSaturation),
                        ),
                        Entry::item(
                            tr("亮度/对比度 ..."),
                            "",
                            true,
                            Act::Filter(FilterKind::BrightnessContrast),
                        ),
                    ],
                ),
                Entry::Sep,
                Entry::sub(
                    tr("模糊"),
                    vec![Entry::item(
                        tr("高斯模糊 ..."),
                        "",
                        true,
                        Act::Filter(FilterKind::GaussianBlur),
                    )],
                ),
            ],
        }
    }

    fn view_menu(&self) -> Menu<Act> {
        Menu {
            title: tr("视图(&V)"),
            entries: vec![
                Entry::item(tr("新建视图(&N)"), "", true, Act::NewDockedView),
                Entry::item(tr("新建浮动视图(&L)"), "", true, Act::NewView),
                Entry::Sep,
                Entry::item(tr("关闭视图(&C)"), "Ctrl+W", true, Act::CloseDoc),
                Entry::item(tr("关闭所有视图(&A)"), "", true, Act::CloseAllViews),
                Entry::Sep,
                Entry::item(tr("放大(&I)"), "", true, Act::ZoomIn),
                Entry::item(tr("缩小(&O)"), "", true, Act::ZoomOut),
                Entry::item(
                    tr("逆时针旋转(&W)"),
                    "Shift+PageUp",
                    true,
                    Act::RotateView(false),
                ),
                Entry::item(
                    tr("顺时针旋转(&R)"),
                    "Shift+PageDown",
                    true,
                    Act::RotateView(true),
                ),
                check(tr("水平翻转(&V)"), "H", self.view.mirror, Act::MirrorView),
                Entry::Sep,
                Entry::item(tr("&100% 大小"), "Ctrl+Alt+0", true, Act::Zoom100),
                Entry::item(tr("按窗口大小缩放视图(&F)"), "Ctrl+0", true, Act::Fit),
                Entry::item(
                    tr("重置视图的显示位置(&H)"),
                    "Home",
                    true,
                    Act::ResetPosition,
                ),
                Entry::item(
                    tr("重置视图的显示角度(&G)"),
                    "Shift+Home",
                    true,
                    Act::ResetAngle,
                ),
            ],
        }
    }

    fn window_menu(&self, c: &UiConfig) -> Menu<Act> {
        let show = |label: &str, on: bool, s: Show| Entry::check(label, "", on, true, Act::Show(s));
        let mut window = Menu {
            title: tr("窗口(&W)"),
            entries: vec![
                Entry::item(tr("打开参考图…"), "", true, Act::OpenReferenceImage),
                Entry::Sep,
                Entry::sub(
                    tr("显示操作面板(&S)"),
                    vec![
                        show(
                            tr("显示导航器操作面板(&N)"),
                            c.show_navigator,
                            Show::Navigator,
                        ),
                        show(tr("显示图层操作面板(&L)"), c.show_layers, Show::Layers),
                        show(tr("显示颜色操作面板(&C)"), c.show_color, Show::Color),
                        show(tr("显示工具操作面板(&T)"), c.show_tools, Show::Tools),
                        Entry::Sep,
                        show(tr("显示快捷栏(&Q)"), c.show_quick_bar, Show::QuickBar),
                        show(tr("显示视图选择栏(&I)"), c.show_view_tabs, Show::ViewTabs),
                        show(tr("显示状态栏(&U)"), c.show_status_bar, Show::StatusBar),
                        show(
                            tr("显示视图滚动条(&V)"),
                            c.show_scroll_bars,
                            Show::ScrollBars,
                        ),
                        Entry::Sep,
                        show(tr("显示色轮(&O)"), c.show_wheel, Show::Wheel),
                        show(tr("显示 &RGB 滑块"), c.show_rgb, Show::Rgb),
                        show(tr("显示 &HSV/HSL 滑块"), c.show_hsv, Show::Hsv),
                        show(tr("显示中间色条(&G)"), c.show_mid_bars, Show::MidBars),
                        show(tr("显示色板(&P)"), c.show_swatches, Show::Swatches),
                        show(tr("显示调色盘(&S)"), c.show_scratchpad, Show::Scratchpad),
                        Entry::Sep,
                        check(
                            tr("显示光标位置信息"),
                            "",
                            self.show_cursor_info,
                            Act::CursorInfo,
                        ),
                        show(
                            tr("显示画笔预览(&B)"),
                            c.show_brush_preview,
                            Show::BrushPreview,
                        ),
                    ],
                ),
                Entry::sub(
                    tr("分离操作面板(&P)"),
                    vec![
                        Entry::check(
                            tr("分离导航器操作面板(&N)"),
                            "",
                            c.detached[0],
                            true,
                            Act::Detach(0),
                        ),
                        Entry::check(
                            tr("分离图层操作面板(&L)"),
                            "",
                            c.detached[1],
                            true,
                            Act::Detach(1),
                        ),
                        Entry::check(
                            tr("分离颜色操作面板(&C)"),
                            "",
                            c.detached[2],
                            true,
                            Act::Detach(2),
                        ),
                        Entry::check(
                            tr("分离工具操作面板(&T)"),
                            "",
                            c.detached[3],
                            true,
                            Act::Detach(3),
                        ),
                    ],
                ),
                Entry::sub(
                    tr("用户界面缩放(&A)"),
                    vec![
                        Entry::radio(
                            tr("自动(&A)"),
                            c.scale == UiScale::Auto,
                            true,
                            Act::Scale(UiScale::Auto),
                        ),
                        Entry::radio(
                            "&100%",
                            c.scale == UiScale::P100,
                            true,
                            Act::Scale(UiScale::P100),
                        ),
                        Entry::radio(
                            "1&25%",
                            c.scale == UiScale::P125,
                            true,
                            Act::Scale(UiScale::P125),
                        ),
                        Entry::radio(
                            "150%(&3)",
                            c.scale == UiScale::P150,
                            true,
                            Act::Scale(UiScale::P150),
                        ),
                        Entry::radio(
                            "200%(&4)",
                            c.scale == UiScale::P200,
                            true,
                            Act::Scale(UiScale::P200),
                        ),
                    ],
                ),
                Entry::Sep,
                check(
                    tr("画笔工具显示画笔大小圆形(&Z)"),
                    "",
                    c.size_circle,
                    Act::SizeCircle,
                ),
                check(
                    tr("画笔工具使用圆点光标(&D)"),
                    "",
                    c.dot_cursor,
                    Act::DotCursor,
                ),
                check(
                    tr("只用数值显示画笔大小列表的项目(&N)"),
                    "",
                    c.size_numbers_only,
                    Act::SizeNumbersOnly,
                ),
                check(
                    tr("在上面显示画笔大小列表(&U)"),
                    "",
                    c.size_list_on_top,
                    Act::SizeListOnTop,
                ),
                Entry::Sep,
                check(
                    tr("显示所有的操作面板(&E)"),
                    "Tab",
                    c.show_all_panels,
                    Act::AllPanels,
                ),
                check(
                    tr("全屏模式(&F)"),
                    "F11, Shift+Tab",
                    self.fullscreen,
                    Act::FullScreen,
                ),
                Entry::Sep,
                check(
                    tr("靠右显示导航器和图层的操作面板(&L)"),
                    "",
                    c.nav_layer_right,
                    Act::NavLayerRight,
                ),
                check(
                    tr("靠右显示颜色和工具的面板(&T)"),
                    "",
                    c.color_tool_right,
                    Act::ColorToolRight,
                ),
                Entry::Sep,
                Entry::sub(
                    tr("HSV/HSL 模式(&M)"),
                    vec![
                        Entry::radio(
                            "&V-HSV",
                            c.hsv_mode == HsvMode::VHsv,
                            true,
                            Act::HsvMode(HsvMode::VHsv),
                        ),
                        Entry::radio(
                            "HS&L",
                            c.hsv_mode == HsvMode::Hsl,
                            true,
                            Act::HsvMode(HsvMode::Hsl),
                        ),
                        Entry::radio(
                            "&HSV",
                            c.hsv_mode == HsvMode::Hsv,
                            true,
                            Act::HsvMode(HsvMode::Hsv),
                        ),
                    ],
                ),
                Entry::sub(
                    tr("色板项目大小(&W)"),
                    vec![
                        Entry::radio(
                            tr("大(&L)"),
                            c.swatch_size == SwatchSize::Large,
                            true,
                            Act::SwatchSize(SwatchSize::Large),
                        ),
                        Entry::radio(
                            tr("中(&M)"),
                            c.swatch_size == SwatchSize::Medium,
                            true,
                            Act::SwatchSize(SwatchSize::Medium),
                        ),
                        Entry::radio(
                            tr("小(&S)"),
                            c.swatch_size == SwatchSize::Small,
                            true,
                            Act::SwatchSize(SwatchSize::Small),
                        ),
                    ],
                ),
            ],
        };
        window.entries.push(Entry::Sep);
        window
            .entries
            .push(Entry::item(tr("关闭当前视图"), "", true, Act::CloseDoc));
        window.entries.push(Entry::item(
            tr("关闭所有视图"),
            "",
            true,
            Act::CloseAllViews,
        ));
        for index in 0..self.doc_count().min(10) {
            let (name, modified, zoom) = self.view_info(index);
            window.entries.push(Entry::radio(
                format!(
                    "&{} {}{} ({:.0}%)",
                    (index + 1) % 10,
                    name.replace('&', "&&"),
                    if modified { " (*)" } else { "" },
                    zoom * 100.0
                ),
                index == self.active,
                true,
                Act::SwitchDoc(index),
            ));
        }
        window
    }

    fn other_menu(c: &UiConfig, active: Option<&Layer>) -> Menu<Act> {
        Menu {
            title: tr("其他(&O)"),
            entries: vec![
                Entry::check(tr("允许 AI 连接（MCP）"), "", c.mcp_enabled, true, Act::Mcp),
                Entry::Sep,
                Entry::item(tr("素材/工具管理器(&A) ..."), "", true, Act::AssetManager),
                Entry::sub(
                    tr("从当前图层制作素材"),
                    [
                        (tr("图层纸张质感…"), sumi_core::texture::Kind::Paper),
                        (tr("笔刷形状…"), sumi_core::texture::Kind::Blot),
                        (tr("散布图像…"), sumi_core::texture::Kind::Scatter),
                        (tr("笔刷纹理…"), sumi_core::texture::Kind::BrushTexture),
                    ]
                    .into_iter()
                    .map(|(label, kind)| {
                        Entry::item(
                            label,
                            "",
                            active.is_some_and(super::asset_manager::sampleable_layer),
                            Act::CreateAsset(kind),
                        )
                    })
                    .collect(),
                ),
                // sumi: SAI reads these from its own folders
                Entry::item(tr("SAI 素材文件夹(&F) ..."), "", true, Act::AssetFolder),
                Entry::item(tr("导入 SAI 工具(&I) ..."), "", true, Act::ImportSaiTools),
                Entry::Sep,
                Entry::item(tr("快捷键设置(&K) ..."), "", true, Act::KeysDialog),
                Entry::item(tr("设置(&O) ..."), "", true, Act::Settings),
                Entry::Sep,
                off(tr("系统 ID(&S) ...")),
                // sumi: SAI 2 has no About window
                Entry::item(tr("关于 sumi(&B) ..."), "", true, Act::About),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Lang, tr_in};
    use crate::ui::paint::split_mnemonic;

    #[test]
    fn english_layer_mnemonics_reach_the_displayed_actions() {
        let doc = Document::new(1, 1, None).unwrap();
        let menu = App::layer_menu(&doc, doc.layers.first(), true, false, false, |key| {
            tr_in(Lang::En, key)
        });
        let action = |key| {
            menu.entries.iter().find_map(|entry| match entry {
                Entry::Item {
                    label,
                    enabled: true,
                    action,
                    ..
                } if split_mnemonic(label).1.is_some_and(|(_, c)| c == key) => Some(action),
                _ => None,
            })
        };
        assert!(matches!(action('C'), Some(Act::DuplicateLayer)));
        assert!(matches!(action('G'), Some(Act::RotateLayer(true))));
        assert!(matches!(action('S'), Some(Act::MergeVisible)));
        assert!(matches!(action('V'), Some(Act::FlipLayer(false))));
    }
}
