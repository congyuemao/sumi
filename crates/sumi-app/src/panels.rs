//! Menu bar, tool panel and dialogs (the layer panel is in `layers`).

use eframe::egui::{self, RichText, Slider};
use sumi_core::brush::HARDNESS_STEPS;
use sumi_core::gridwarp::GridKind;
use sumi_core::resample::Mode;
use sumi_core::stabilizer::Level;
use sumi_core::{BlendMode, ToolKind};

use crate::app::{App, CanvasTool, ToolPick, mode_name, tool_name};
use crate::i18n::{tr, trc, trf};
use crate::xform::XformKind;

/// Menu label of each blend mode (shown in `BlendMode::MENU` order, as in SAI 2).
pub fn blend_name(mode: BlendMode) -> &'static str {
    use BlendMode::*;
    match mode {
        Normal => tr("正常"),
        Multiply => tr("正片叠底"),
        Screen => tr("滤色"),
        Overlay => tr("叠加"),
        Shade => tr("阴影"),
        Shine => tr("发光"),
        ShadeShine => tr("明暗"),
        Burn => tr("加深"),
        Dodge => tr("减淡"),
        BurnDodge => tr("加深/减淡"),
        Darken => tr("变暗"),
        ColorBurn => tr("颜色加深"),
        LinearBurn => tr("线性加深"),
        DarkerColor => tr("深色"),
        Lighten => tr("变亮"),
        ColorDodge => tr("颜色减淡"),
        LinearDodge => tr("线性减淡（添加）"),
        LighterColor => tr("浅色"),
        SoftLight => tr("柔光"),
        HardLight => tr("强光"),
        VividLight => tr("亮光"),
        LinearLight => tr("线性光"),
        PinLight => tr("点光"),
        HardMix => tr("实色混合"),
        TsHardMix => tr("[TS] 实色混合"),
        TsDifference => tr("[TS] 差值"),
        Difference => tr("差值"),
        Exclusion => tr("排除"),
        Subtract => tr("减去"),
        Divide => tr("划分"),
        Hue => tr("色相"),
        Saturation => tr("饱和度"),
        Color => tr("颜色"),
        Luminosity => tr("明度"),
    }
}

/// A 0..=1 value edited as a percentage slider.
fn percent(ui: &mut egui::Ui, v: &mut f32, hover: &str) {
    let mut pct = *v * 100.0;
    let resp = ui.add(Slider::new(&mut pct, 0.0..=100.0).suffix("%"));
    let resp = if hover.is_empty() {
        resp
    } else {
        resp.on_hover_text(hover)
    };
    if resp.changed() {
        *v = (pct / 100.0).clamp(0.0, 1.0);
    }
}

pub fn tool_panel(app: &mut App, ui: &mut egui::Ui) {
    ui.add_space(6.0);
    // SAI's tool grid: the move and selection tools, then the brushes.
    // The names flow onto as many rows as the panel's width needs (a long
    // language or a narrow window), rather than three columns running past
    // the panel's edge.
    ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
    ui.horizontal_wrapped(|ui| {
        for tool in CanvasTool::ALL {
            let hint = match (tool.key(), tool) {
                (Some(k), _) => trf("快捷键 {key}", &[("key", &format_args!("{k:?}"))]),
                (None, CanvasTool::Move) => tr("任何工具下 Ctrl+拖动也可移动").into(),
                (None, CanvasTool::Picker) => tr("使用笔刷工具时，Alt+单击或右键也可取色").into(),
                (None, _) => tr("没有默认快捷键").into(),
            };
            let label = RichText::new(tool.name()).size(14.0);
            if ui
                .selectable_label(app.tool.canvas() == Some(tool), label)
                .on_hover_text(hint)
                .clicked()
            {
                app.set_canvas_tool(tool);
            }
        }
    });
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        for tool in ToolKind::ALL {
            let key = App::tool_shortcut(&app.keymap, ToolPick::Brush(tool));
            let hint = if key.is_empty() {
                tr("快捷键 无（X 用于交换颜色）").into()
            } else {
                trf("快捷键 {key}", &[("key", &key)])
            };
            let label = RichText::new(tool_name(tool)).size(15.0);
            let on = app.tool.canvas().is_none() && app.tool.brush() == tool;
            if ui.selectable_label(on, label).on_hover_text(hint).clicked() {
                app.set_brush_tool(tool);
            }
        }
    });
    ui.separator();

    if app.tool.canvas().is_none() {
        brush_section(app, ui);
    }
    canvas_tool_options(app, ui);
}

/// Options of the move / selection / wand / bucket / picker tools and the
/// transform in progress (egui widgets until they get SAI's look).
pub fn canvas_tool_options(app: &mut App, ui: &mut egui::Ui) {
    if app.doc.transform.is_some() {
        transform_section(app, ui);
        ui.separator();
    }
    match app.tool.canvas() {
        Some(CanvasTool::Text) => {
            let (_, area) =
                ui.allocate_space(egui::vec2(ui.available_width(), 150.0 * app.metrics.scale));
            app.tool_options(ui, area);
        }
        Some(CanvasTool::Zoom) => {
            let (_, area) =
                ui.allocate_space(egui::vec2(ui.available_width(), 420.0 * app.metrics.scale));
            app.tool_options(ui, area);
        }
        Some(CanvasTool::Move) => move_section(app, ui),
        Some(CanvasTool::Rect | CanvasTool::Lasso) => selection_section(app, ui),
        Some(CanvasTool::Wand) => {
            wand_section(app, ui);
            ui.separator();
            selection_section(app, ui);
        }
        Some(CanvasTool::Shape) => {
            use sumi_core::linework::FigureKind;
            for (label, kind) in [
                (tr("矩形"), FigureKind::Rectangle),
                (tr("椭圆"), FigureKind::Ellipse),
                (tr("三角形"), FigureKind::Triangle),
            ] {
                ui.radio_value(&mut app.shape_kind, kind, label);
            }
        }
        Some(CanvasTool::Rotate) => {
            ui.label(tr("拖动旋转视图"));
        }
        Some(CanvasTool::Hand) => {
            ui.label(tr("拖动平移视图"));
        }
        Some(CanvasTool::Gradient) => {
            ui.label(tr("拖动以绘制渐变线，按 Enter 确定，按 Esc 中止"));
        }
        Some(CanvasTool::Bucket) => {
            ui.label(tr("单击以填充颜色相近的连续区域（有选区时仅填充选区内部）"));
            bucket_section(app, ui);
        }
        Some(CanvasTool::Picker) => {
            ui.label(tr(
                "单击或拖动以取色；使用任意笔刷工具时，Alt+单击或右键也可取色",
            ));
            ui.horizontal(|ui| {
                ui.selectable_value(&mut app.pick_merged, true, trc("color_picker", "拼合图像"));
                ui.selectable_value(&mut app.pick_merged, false, tr("当前图层"));
            });
        }
        None => {}
    }
}

/// A small help line that wraps in narrow panels.
fn hint(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).small()).wrap());
}

fn resample_combo(ui: &mut egui::Ui, id: &str, mode: &mut Mode) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(mode_name(*mode))
        .show_ui(ui, |ui| {
            for m in Mode::ALL {
                ui.selectable_value(mode, m, mode_name(m));
            }
        });
}

fn transform_section(app: &mut App, ui: &mut egui::Ui) {
    ui.label(RichText::new(tr("变换")).strong().size(15.0));
    let current = app.doc.transform.as_ref().map(|t| t.kind());
    ui.horizontal_wrapped(|ui| {
        for kind in XformKind::ALL {
            if ui
                .selectable_label(current == Some(kind), kind.name())
                .clicked()
            {
                app.set_transform_kind(kind);
            }
        }
    });
    egui::Grid::new("transform")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label(tr("重采样"));
            resample_combo(ui, "transform-mode", &mut app.resample);
            ui.end_row();
            if current == Some(XformKind::Deform) {
                ui.label(tr("透视"));
                if ui
                    .add(Slider::new(&mut app.perspective, 0.0..=100.0))
                    .on_hover_text(tr("0＝双线性变形（默认），100＝透视"))
                    .changed()
                    && let Some(t) = app.doc.transform.as_mut()
                {
                    t.perspective = f64::from(app.perspective / 100.0);
                    t.dirty = true;
                }
                ui.end_row();
            }
            if current == Some(XformKind::Grid) {
                ui.label(tr("网格"));
                ui.horizontal(|ui| {
                    let (mut c, mut r) = app.grid_size;
                    let a = ui.add(egui::DragValue::new(&mut c).range(1..=32));
                    ui.label("×");
                    let b = ui.add(egui::DragValue::new(&mut r).range(1..=32));
                    if a.changed() || b.changed() {
                        app.grid_size = (c, r);
                    }
                });
                ui.end_row();
                ui.label(tr("方式"));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut app.grid_kind, GridKind::Lattice, tr("格子"));
                    ui.selectable_value(
                        &mut app.grid_kind,
                        GridKind::Mesh,
                        trc("grid_warp", "曲线"),
                    );
                });
                ui.end_row();
                // a new grid size or kind restarts an untouched grid
                let (size, kind) = (app.grid_size, app.grid_kind);
                if let Some(t) = app.doc.transform.as_mut()
                    && let Some(g) = &t.grid
                    && (g.cols, g.rows, g.kind) != (size.0, size.1, kind)
                    && t.untouched()
                {
                    t.set_grid(size.0, size.1, kind);
                }
            }
        });
    ui.horizontal(|ui| {
        if ui.button(tr("应用 (Enter)")).clicked() {
            app.finish_transform(true);
        }
        if ui.button(tr("取消 (Esc)")).clicked() {
            app.finish_transform(false);
        }
    });
    hint(
        ui,
        tr(
            "拖动手柄缩放（Shift 保持比例），框外拖动旋转，框内拖动移动；Ctrl+拖动角点：自由变形；双击应用",
        ),
    );
}

fn move_section(app: &mut App, ui: &mut egui::Ui) {
    ui.label(tr("拖动：移动选中部分（无选区时移动整个图层）"));
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("水平翻转")).clicked() {
            app.flip_layer(true);
        }
        if ui.button(tr("垂直翻转")).clicked() {
            app.flip_layer(false);
        }
        if ui.button(tr("顺时针 90°")).clicked() {
            app.rotate_layer(true);
        }
        if ui.button(tr("逆时针 90°")).clicked() {
            app.rotate_layer(false);
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("变换 (Ctrl+T)")).clicked() {
            app.begin_transform(XformKind::Free);
        }
        if ui.button(tr("自由变形")).clicked() {
            app.begin_transform(XformKind::Deform);
        }
        if ui.button(tr("网格变形")).clicked() {
            app.begin_transform(XformKind::Grid);
        }
    });
    ui.horizontal(|ui| {
        ui.label(tr("重采样"));
        resample_combo(ui, "move-mode", &mut app.resample);
    });
}

fn selection_section(app: &mut App, ui: &mut egui::Ui) {
    match app.tool.canvas() {
        Some(CanvasTool::Rect) => ui.label(tr("拖动选择矩形；单击取消选择")),
        Some(CanvasTool::Lasso) => ui.label(tr(
            "拖动以圈选，或逐点单击；双击、按 Enter 或单击起点闭合，按 Esc 放弃",
        )),
        _ => ui.label(tr("单击选择颜色相近的连续区域")),
    };
    hint(ui, tr("Shift 添加　Alt 减去　Shift+Alt 交集"));
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("全选")).clicked() {
            app.select_all();
        }
        if ui
            .add_enabled(app.has_selection(), egui::Button::new(tr("取消选择")))
            .clicked()
        {
            app.deselect();
        }
        if ui.button(tr("反选")).clicked() {
            app.invert_selection();
        }
    });
}

fn wand_section(app: &mut App, ui: &mut egui::Ui) {
    let w = &mut app.wand;
    egui::Grid::new("wand")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label(tr("色差"));
            ui.add(Slider::new(&mut w.tolerance, 0..=255))
                .on_hover_text(tr("与单击处颜色的最大差异（0＝完全相同）"));
            ui.end_row();
            ui.label(tr("闭合间隙"));
            ui.add(Slider::new(&mut w.gap, 0..=20).suffix(" px"))
                .on_hover_text(tr("将线条上小于此值 2 倍的缺口视为封闭"));
            ui.end_row();
            ui.label(tr("扩展"));
            ui.add(Slider::new(&mut w.expand, 0..=10).suffix(" px"))
                .on_hover_text(tr("选区向线条下方扩展"));
            ui.end_row();
            ui.label(tr("取样"));
            ui.horizontal(|ui| {
                ui.selectable_value(&mut w.merged, false, tr("当前图层"));
                ui.selectable_value(&mut w.merged, true, tr("合成图像"));
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut w.omissions, tr("减少遗漏"))
                .on_hover_text(tr("同时选中区域边缘的半透明小点（线条末端）"));
            ui.end_row();
        });
}

/// Foreground and background colors, swap, and the transparent color.
fn color_row(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(tr("前景"));
        egui::color_picker::color_edit_button_srgb(ui, &mut app.color.0)
            .on_hover_text(app.color.to_string());
        if ui
            .small_button("⇄")
            .on_hover_text(tr("交换前景色和背景色（X）"))
            .clicked()
        {
            app.swap_colors();
        }
        ui.label(tr("背景"));
        egui::color_picker::color_edit_button_srgb(ui, &mut app.bg_color.0)
            .on_hover_text(app.bg_color.to_string());
    });
    ui.horizontal(|ui| {
        ui.toggle_value(&mut app.transparent_paint, tr("透明色"))
            .on_hover_text(tr("以透明色绘制＝以当前笔刷擦除（-）"));
        if app.transparent_paint {
            hint(ui, tr("（正在用透明色画）"));
        } else {
            if ui
                .button(egui::RichText::new(app.color.to_string()).monospace())
                .on_hover_text(tr("输入十六进制颜色"))
                .clicked()
            {
                app.edit_foreground();
            }
        }
    });
}

fn bucket_section(app: &mut App, ui: &mut egui::Ui) {
    let w = &mut app.bucket;
    egui::Grid::new("bucket")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label(tr("色差"));
            ui.add(Slider::new(&mut w.tolerance, 0..=255))
                .on_hover_text(tr("与单击处颜色的最大差异（0＝完全相同）"));
            ui.end_row();
            ui.label(tr("闭合间隙"));
            ui.add(Slider::new(&mut w.gap, 0..=20).suffix(" px"))
                .on_hover_text(tr("将线条上小于此值 2 倍的缺口视为封闭"));
            ui.end_row();
            ui.label(tr("扩展"));
            ui.add(Slider::new(&mut w.expand, 0..=10).suffix(" px"))
                .on_hover_text(tr("填充向线条下方扩展"));
            ui.end_row();
            ui.label(tr("取样"));
            ui.horizontal(|ui| {
                ui.selectable_value(&mut w.merged, false, tr("当前图层"));
                ui.selectable_value(&mut w.merged, true, tr("合成图像"));
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut w.omissions, tr("减少遗漏"));
            ui.end_row();
        });
}

fn brush_section(app: &mut App, ui: &mut egui::Ui) {
    let tool = app.tool.brush();
    if tool != ToolKind::Eraser {
        color_row(app, ui);
    }
    let b = app.brush_mut();
    egui::Grid::new("brush")
        .num_columns(2)
        .spacing([8.0, 6.0])
        .show(ui, |ui| {
            ui.label(tr("大小"));
            ui.add(
                Slider::new(&mut b.size, 0.5..=500.0)
                    .logarithmic(true)
                    .suffix(" px"),
            );
            ui.end_row();

            ui.label(tr("最小大小"));
            ui.horizontal(|ui| {
                ui.checkbox(&mut b.size_by_pressure, "")
                    .on_hover_text(tr("笔压影响大小"));
                ui.add_enabled_ui(b.size_by_pressure, |ui| {
                    percent(ui, &mut b.min_size, tr("笔压为 0 时的大小"));
                });
            });
            ui.end_row();

            ui.label(tr("浓度"));
            percent(ui, &mut b.density, "");
            ui.end_row();

            ui.label(tr("最小浓度"));
            ui.horizontal(|ui| {
                ui.checkbox(&mut b.density_by_pressure, "")
                    .on_hover_text(tr("笔压影响浓度"));
                ui.add_enabled_ui(b.density_by_pressure, |ui| {
                    percent(ui, &mut b.min_density, tr("笔压为 0 时的浓度"));
                });
            });
            ui.end_row();

            ui.label(tr("硬度"));
            ui.horizontal(|ui| {
                // SAI's five edge steps, softest to hardest.
                for (i, &h) in HARDNESS_STEPS.iter().enumerate() {
                    let on = (b.hardness - h).abs() < 1e-4;
                    if ui
                        .selectable_label(on, format!("{}", i + 1))
                        .on_hover_text(trf(
                            "硬度 {percent}%",
                            &[("percent", &format_args!("{:.0}", h * 100.0))],
                        ))
                        .clicked()
                    {
                        b.hardness = h;
                    }
                }
            });
            ui.end_row();

            ui.label(tr("间距"));
            let mut sp = b.spacing * 100.0;
            if ui
                .add(Slider::new(&mut sp, 0.0..=200.0).suffix("%"))
                .on_hover_text(tr("相邻笔印的距离，占笔刷直径的比例。0＝自动"))
                .changed()
            {
                b.spacing = sp / 100.0;
            }
            ui.end_row();

            if tool.mixes() {
                ui.label(tr("混色"));
                percent(ui, &mut b.blending, tr("画布颜色混入颜料的比例"));
                ui.end_row();

                ui.label(tr("水分量"));
                percent(ui, &mut b.dilution, tr("颜料吸收画布透明度的程度"));
                ui.end_row();

                ui.label(tr("色延伸"));
                percent(ui, &mut b.persistence, tr("吸起的颜色沿笔画拖多远"));
                ui.end_row();

                ui.label(tr("笔压→混色"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut b.blend_by_pressure, "")
                        .on_hover_text(tr("笔压低于阈值时仅晕开，不添加笔刷颜色"));
                    ui.add_enabled_ui(b.blend_by_pressure, |ui| {
                        percent(ui, &mut b.blur_pressure, tr("阈值（模糊笔压）"));
                    });
                });
                ui.end_row();
            }
        });

    egui::CollapsingHeader::new(tr("高级"))
        .id_salt(("advanced", tool))
        .show(ui, |ui| {
            egui::Grid::new("brush-advanced")
                .num_columns(2)
                .spacing([8.0, 6.0])
                .show(ui, |ui| {
                    ui.label(tr("锐利度"));
                    percent(ui, &mut b.sharpness, tr("细笔的边缘更锐利"));
                    ui.end_row();

                    ui.label(tr("浓度增强"));
                    percent(ui, &mut b.amplify, "SAI Amplify Density");
                    ui.end_row();

                    ui.label(tr("旧版笔压"));
                    ui.checkbox(&mut b.ver1_density, "")
                        .on_hover_text(tr("SAI Ver1 Prs Spec.：笔压按旧版规则影响浓度"));
                    ui.end_row();
                });
            if ui.button(tr("恢复默认")).clicked() {
                *b = tool.basic_preset();
            }
        });

    ui.horizontal(|ui| {
        ui.label(tr("防抖"));
        egui::ComboBox::from_id_salt("stabilizer")
            .selected_text(app.stabilizer.to_string())
            .show_ui(ui, |ui| {
                for level in Level::all() {
                    ui.selectable_value(&mut app.stabilizer, level, level.to_string());
                }
            })
            .response
            .on_hover_text(tr(
                "0 不平滑；1–15 取最近 N 个点的平均；S-1～S-7 更强的两级平滑",
            ));
    });
}

pub fn open_warnings_window(app: &mut App, ctx: &egui::Context) {
    if app.doc.open_warnings.is_empty() {
        return;
    }
    let mut open = true;
    egui::Window::new(tr("打开文件时的提示"))
        .collapsible(false)
        .default_width(420.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(tr("sumi 尚不支持以下内容，已作近似处理或跳过："));
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    for w in &app.doc.open_warnings {
                        ui.label(format!("• {}", crate::i18n::notice(w)));
                    }
                });
        });
    if !open {
        app.doc.open_warnings.clear();
    }
}
