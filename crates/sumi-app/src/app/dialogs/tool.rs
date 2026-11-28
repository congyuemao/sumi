use eframe::egui::{self, Id, Ui, pos2, vec2};
use sumi_core::stabilizer::StabilizerMode;

use crate::app::App;
use crate::i18n::{tr, trf};
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets::{self, DropItem};

impl App {
    pub(super) fn confirm_tool_record(&mut self, ctx: &egui::Context) {
        let Some(slot) = self.confirm_record else {
            return;
        };
        let m = self.metrics;
        // SAI 2 asks for confirmation here too. Sumi uses its standard modal
        // layout; SAI's dialog size is not matched.
        let answer = dlg::show(
            ctx,
            "sumi-record-confirm",
            tr("确认操作"),
            vec2(336.0, 118.0),
            false,
            &m,
            |ui, content| {
                let pad = (14.0 * m.scale).round();
                dlg::note(
                    ui,
                    content.min + vec2(pad, pad),
                    content.width() - 2.0 * pad,
                    tr("是否记录当前工具设置？"),
                    t::TEXT,
                    &m,
                );
                match dlg::footer(ui, content, &m, &[(tr("是"), true), (tr("否"), true)]) {
                    Some(0) => Some(Answer::Ok),
                    Some(_) => Some(Answer::Cancel),
                    None => None,
                }
            },
        );
        if let Some(answer) = answer {
            self.confirm_record = None;
            if answer == Answer::Ok {
                self.record_tool_settings(slot);
            }
        }
    }

    /// 属性 of a tool (SAI: 405×256; sumi adds its brush details below,
    /// so the dialog is taller).
    pub(super) fn tool_props_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.tool_ui.props.take() else {
            return;
        };
        let m = self.metrics;
        let s = m.scale;
        let q = |v: f32| (v * s).round();
        let title = trf("属性 - {name}", &[("name", &d.name)]);
        use super::tool_panel::PropertyTarget;
        let custom = match d.target {
            PropertyTarget::Custom(uid) => {
                let Some(i) = self.custom_index(uid) else {
                    dlg::reset_focus(ctx, &[Id::unique("tp-name")]);
                    return;
                };
                Some(i)
            }
            _ => None,
        };
        let key = match custom {
            Some(i) => self
                .keymap
                .get(&self.custom_tools[i].action_id())
                .iter()
                .map(crate::keymap::Chord::label)
                .collect::<Vec<_>>()
                .join(tr("，")),
            None => super::tool_key(d.draft.tool)
                .map(|k| format!("{k:?}"))
                .unwrap_or_default(),
        };
        let b = &mut d.draft;
        let e = dlg::left_labels(
            ctx,
            &[
                tr("工具名："),
                tr("其他："),
                tr("快捷键："),
                tr("手抖修正方式："),
                tr("手抖修正强度："),
                tr("间距："),
                tr("锐利度："),
                tr("浓度增强："),
            ],
            93.0,
            &m,
        );
        // the notes after the name boxes end inside the window too
        let notes = dlg::label_room(
            ctx,
            &[
                tr("（不超过 8 个半角字符或 4 个全角字符）"),
                tr("(显示在工具名下方)"),
            ],
            200.0,
            &m,
        );
        let inherit = dlg::label_room(ctx, &[tr("继承")], 30.0, &m);
        let answer = dlg::show(
            ctx,
            "sumi-tool-props",
            &title,
            vec2(405.0 + e + notes, 376.0),
            true,
            &m,
            |ui, c| {
                let x = c.min.x + q(99.0 + e);
                let lr = c.min.x + q(93.0 + e);
                let h = q(21.0);
                let row = |ui: &Ui, y: f32, label: &str| {
                    dlg::label_right(ui, lr, c.min.y + y + h / 2.0, label, &m)
                };
                row(ui, q(13.0), tr("工具名："));
                if custom.is_some() {
                    dlg::focus_once(ui, Id::unique("tp-name"), d.name.chars().count());
                    dlg::text_box(
                        ui,
                        r(x, c.min.y + q(13.0), q(84.0), h),
                        Id::unique("tp-name"),
                        &mut d.name,
                        false,
                        &m,
                    );
                } else {
                    // the built-in tools keep their names in sumi
                    let mut n = d.name.clone();
                    dlg::text_box(
                        ui,
                        r(x, c.min.y + q(13.0), q(84.0), h),
                        Id::unique("tp-name-ro"),
                        &mut n,
                        false,
                        &m,
                    );
                }
                paint::text_at(
                    ui.painter(),
                    x + q(90.0),
                    c.min.y + q(13.0) + h / 2.0,
                    tr("（不超过 8 个半角字符或 4 个全角字符）"),
                    m.font,
                    t::TEXT,
                );
                row(ui, q(42.0), tr("其他："));
                dlg::text_box(
                    ui,
                    r(x, c.min.y + q(42.0), q(84.0), h),
                    Id::unique("tp-note"),
                    &mut d.note,
                    false,
                    &m,
                );
                paint::text_at(
                    ui.painter(),
                    x + q(90.0),
                    c.min.y + q(42.0) + h / 2.0,
                    tr("(显示在工具名下方)"),
                    m.font,
                    t::TEXT,
                );
                row(ui, q(71.0), tr("快捷键："));
                let kb = r(x, c.min.y + q(71.0), q(285.0), h);
                paint::sai_box(ui.painter(), kb, &paint::SUNKEN);
                paint::text_at(
                    ui.painter(),
                    kb.min.x + q(5.0),
                    kb.center().y,
                    &key,
                    m.font,
                    t::TEXT_DISABLED,
                );
                row(ui, q(106.0), tr("手抖修正方式："));
                let freehand = match d.target {
                    PropertyTarget::Brush(_) | PropertyTarget::Selection(_) => true,
                    PropertyTarget::Pen(tool) => tool == super::pen::PenTool::Pen,
                    PropertyTarget::Custom(_) => custom.is_some_and(|i| {
                        let cell = &self.custom_tools[self.source_index(i)];
                        cell.pen.is_none_or(|p| p.tool == super::pen::PenTool::Pen)
                            && !matches!(
                                cell.role,
                                Some(
                                    super::tools_store::ToolRole::Bucket(_)
                                        | super::tools_store::ToolRole::Gradient(_)
                                )
                            )
                    }),
                };
                // The menu uses SAI 2's values 0 (inherit), 1 (normal) and 2 (Ver.1).
                let labels = ["----", tr("正常方式"), tr("Ver.1方式")];
                let mode = match b.details.stabilizer_mode {
                    StabilizerMode::Inherit => 0,
                    StabilizerMode::Normal => 1,
                    StabilizerMode::Ver1 => 2,
                };
                if let Some(i) = widgets::combo(
                    ui,
                    r(x, c.min.y + q(106.0), q(104.0), h),
                    Id::unique("tp-stab"),
                    labels[mode],
                    &labels.map(|label| DropItem::Text(label.into())),
                    Some(mode),
                    freehand,
                    &m,
                ) {
                    b.details.stabilizer_mode = StabilizerMode::from_sai(i as u32);
                }
                row(ui, q(135.0), tr("手抖修正强度："));
                let levels = sumi_core::stabilizer::Level::all();
                let choices = std::iter::once(DropItem::Text(tr("继承").into()))
                    .chain(levels.iter().map(|l| DropItem::Text(l.to_string())))
                    .collect::<Vec<_>>();
                let label = d
                    .smoothing
                    .and_then(|i| levels.get(i))
                    .map_or_else(|| tr("继承").into(), ToString::to_string);
                if let Some(i) = widgets::combo(
                    ui,
                    r(x, c.min.y + q(135.0), q(64.0 + inherit), h),
                    Id::unique("tp-stab2"),
                    &label,
                    &choices,
                    Some(d.smoothing.map_or(0, |i| i + 1)),
                    custom.is_some_and(|i| {
                        !matches!(
                            self.custom_tools[i].role,
                            Some(
                                super::tools_store::ToolRole::Bucket(_)
                                    | super::tools_store::ToolRole::Gradient(_)
                            )
                        )
                    }),
                    &m,
                ) {
                    d.smoothing = i.checked_sub(1);
                }
                let (response, _) = widgets::check_box(
                    ui,
                    pos2(x, c.min.y + q(163.0)),
                    tr("曲线插值"),
                    b.details.curve_interpolation,
                    freehand,
                    Id::unique("tp-curve"),
                    &m,
                );
                if response.clicked() && freehand {
                    b.details.curve_interpolation = !b.details.curve_interpolation;
                }
                // sumi's own brush details (SAI keeps these elsewhere)
                let y0 = dlg::section(
                    ui,
                    c.min.x + q(7.0),
                    c.max.x - q(7.0),
                    c.min.y + q(188.0),
                    tr("笔刷细节（sumi）"),
                    &m,
                ) + q(6.0);
                let bar = |ui: &mut Ui, y: f32, label: &str, id: &str, frac: f32, text: String| {
                    dlg::label_right(ui, lr, y + q(8.0), label, &m);
                    widgets::value_bar(
                        ui,
                        r(x, y, q(200.0), q(17.0)),
                        Id::unique(id),
                        frac,
                        &text,
                        true,
                        &m,
                    )
                };
                if let Some(f) = bar(
                    ui,
                    y0,
                    tr("间距："),
                    "tp-spacing",
                    b.spacing / 2.0,
                    if b.spacing == 0.0 {
                        tr("自动").into()
                    } else {
                        format!("{:.0}%", b.spacing * 100.0)
                    },
                ) {
                    b.spacing = (f * 200.0).round() / 100.0;
                }
                if let Some(f) = bar(
                    ui,
                    y0 + q(22.0),
                    tr("锐利度："),
                    "tp-sharp",
                    b.sharpness,
                    format!("{:.0}%", b.sharpness * 100.0),
                ) {
                    b.sharpness = (f * 100.0).round() / 100.0;
                }
                if let Some(f) = bar(
                    ui,
                    y0 + q(44.0),
                    tr("浓度增强："),
                    "tp-amp",
                    b.amplify,
                    format!("{:.0}%", b.amplify * 100.0),
                ) {
                    b.amplify = (f * 100.0).round() / 100.0;
                }
                let (resp, _) = widgets::check_box(
                    ui,
                    pos2(x, y0 + q(68.0)),
                    tr("旧版笔压（浓度）"),
                    b.ver1_density,
                    true,
                    Id::unique("tp-ver1"),
                    &m,
                );
                if resp.clicked() {
                    b.ver1_density = !b.ver1_density;
                }
                dlg::ok_cancel(ui, c, &m)
            },
        );
        match answer {
            Some(a) => {
                dlg::reset_focus(ctx, &[Id::unique("tp-name")]);
                if a == Answer::Ok {
                    match d.target {
                        PropertyTarget::Brush(kind) => *self.brush_for_mut(kind) = d.draft,
                        PropertyTarget::Selection(eraser) => {
                            self.sel_brushes[usize::from(eraser)] = d.draft
                        }
                        PropertyTarget::Pen(tool) => self.pen.brushes[tool.slot()] = d.draft,
                        PropertyTarget::Custom(_) => {
                            let i = self.source_index(custom.unwrap());
                            self.custom_tools[i].params = d.draft;
                        }
                    }
                    if let Some(k) = custom {
                        let name = super::fit_tool_name(d.name.trim());
                        if !name.is_empty() {
                            self.custom_tools[k].name = name;
                        }
                        let src = self.source_index(k);
                        self.custom_tools[src].smoothing = d.smoothing;
                        self.custom_tools[k].note = d.note.trim().chars().take(8).collect();
                    }
                }
            }
            None => self.tool_ui.props = Some(d),
        }
    }
}
