//! Tool properties edit the existing ToolProps draft. Linked tools share a
//! brush and smoothing level but retain their own label, note and shortcut.

use eframe::egui::{self, Id, Ui, pos2, vec2};
use sumi_core::stabilizer::StabilizerMode;

use crate::app::{App, ToolPick};
use crate::i18n::{tr, trf};
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets::{self, DropItem};

use super::pen::PenTool;
use super::tool_panel::{PropertyTarget, ToolProps};
use super::tools_store::{ToolRole, ToolSlot};
use sumi_core::{BrushParams, ToolKind};

/// Asked before a tool's record is replaced, and before anything of a tool is
/// thrown away: its settings, the tool, or a group with everything in it.
/// None of these can be undone, and in the menus they sit right beside
/// harmless entries.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ToolQuestion {
    Record(ToolSlot),
    Reset(ResetTool, String),
    Delete(u64),
    DeleteSet(usize),
}

/// Whose settings 初始化设置 puts back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ResetTool {
    Custom(u64),
    Brush(ToolKind),
    Pen(PenTool),
}

impl App {
    /// The question before custom tool `i` is deleted, for the menu's dialog
    /// and the tool manager.
    pub(in crate::app) fn delete_tool_text(&self, i: usize) -> String {
        trf(
            "删除工具“{name}”？此操作无法撤销。",
            &[("name", &self.custom_tools[i].display_name())],
        )
    }

    pub(in crate::app) fn delete_set_text(&self, set: usize) -> Option<String> {
        let name = self.extra_sets.get(set.checked_sub(4)?)?;
        let count = (self.custom_tools.iter())
            .filter(|c| c.set == set && c.pen.is_none())
            .count();
        Some(trf(
            "删除工具组“{name}”？组内的 {count} 个工具将一并删除，此操作无法撤销。",
            &[("name", name), ("count", &count)],
        ))
    }

    /// `None` when what it asks about is gone.
    fn tool_question_text(&self, question: &ToolQuestion) -> Option<String> {
        Some(match question {
            ToolQuestion::Record(_) => tr("是否记录当前工具设置？").into(),
            ToolQuestion::Reset(_, name) => trf(
                "将工具“{name}”恢复为初始设置？此操作无法撤销。",
                &[("name", name)],
            ),
            ToolQuestion::Delete(uid) => self.delete_tool_text(self.custom_index(*uid)?),
            ToolQuestion::DeleteSet(set) => self.delete_set_text(*set)?,
        })
    }

    pub(super) fn tool_question_dialog(&mut self, ctx: &egui::Context) {
        let Some(question) = self.tool_question.take() else {
            return;
        };
        let Some(text) = self.tool_question_text(&question) else {
            return;
        };
        let m = self.metrics;
        let pad = (14.0 * m.scale).round();
        // A long name or language takes more lines than the usual two.
        let width = 328.0 * m.scale - 2.0 * pad;
        let text_h = paint::wrapped_size(ctx, &text, m.font, width, 20).y / m.scale;
        let answer = dlg::show(
            ctx,
            "sumi-tool-question",
            tr("确认操作"),
            vec2(336.0, (text_h + 90.0).max(118.0)),
            false,
            &m,
            |ui, content| {
                dlg::note(
                    ui,
                    content.min + vec2(pad, pad),
                    content.width() - 2.0 * pad,
                    &text,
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
        match (answer, question) {
            (None, question) => self.tool_question = Some(question),
            (Some(Answer::Cancel), _) => {}
            (Some(Answer::Ok), ToolQuestion::Record(slot)) => self.record_tool_settings(slot),
            (Some(Answer::Ok), ToolQuestion::Reset(tool, _)) => self.reset_tool(tool),
            (Some(Answer::Ok), ToolQuestion::Delete(uid)) => {
                if let Some(i) = self.custom_index(uid) {
                    self.delete_custom(i);
                }
            }
            (Some(Answer::Ok), ToolQuestion::DeleteSet(set)) => self.delete_tool_set(set),
        }
    }

    /// 属性 of a tool (SAI: 405×256; sumi adds its brush details below,
    /// so the dialog is taller).
    pub(super) fn tool_props_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.tool_ui.props.take() else {
            return;
        };
        let title = trf("属性 - {name}", &[("name", &d.name)]);
        // Resolve the stable ID every frame. A vanished cell closes the
        // dialog without applying the stale draft to its former index.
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
            None => match d.target {
                PropertyTarget::Brush(kind) => {
                    Self::tool_shortcut(&self.keymap, ToolPick::Brush(kind))
                }
                PropertyTarget::Selection(eraser) => {
                    Self::tool_shortcut(&self.keymap, ToolPick::SelectionPen(eraser))
                }
                // The key table has no entries for the pen layer's tools.
                PropertyTarget::Pen(_) | PropertyTarget::Custom(_) => String::new(),
            },
        };
        // These are read-only lookups. Drawing can now borrow just the draft
        // without retaining a borrow of the tool store through the dialog.
        let options = ToolOptions {
            custom: custom.is_some(),
            freehand: match d.target {
                PropertyTarget::Brush(_) | PropertyTarget::Selection(_) => true,
                PropertyTarget::Pen(tool) => tool == super::pen::PenTool::Pen,
                PropertyTarget::Custom(_) => custom.is_some_and(|i| {
                    let cell = &self.custom_tools[self.source_index(i)];
                    cell.pen.is_none_or(|p| p.tool == super::pen::PenTool::Pen)
                        && allows_smoothing(cell.role.as_ref())
                }),
            },
            level: custom.is_some_and(|i| allows_smoothing(self.custom_tools[i].role.as_ref())),
        };
        match properties(ctx, &self.metrics, &mut d, &title, &key, options) {
            None => self.tool_ui.props = Some(d),
            Some(answer) => {
                dlg::reset_focus(ctx, &[Id::unique("tp-name")]);
                if answer == Answer::Ok {
                    self.apply_tool_properties(d, custom);
                }
            }
        }
    }

    fn apply_tool_properties(&mut self, d: ToolProps, custom: Option<usize>) {
        match d.target {
            PropertyTarget::Brush(kind) => *self.brush_for_mut(kind) = d.draft,
            PropertyTarget::Selection(eraser) => self.sel_brushes[usize::from(eraser)] = d.draft,
            PropertyTarget::Pen(tool) => self.pen.brushes[tool.slot()] = d.draft,
            PropertyTarget::Custom(_) => {
                let i = self.source_index(custom.unwrap());
                self.custom_tools[i].params = d.draft;
            }
        }
        if let Some(k) = custom {
            let text = ToolText::validated(&d.name, &d.opened_name, &d.note);
            if let Some(name) = text.name {
                self.custom_tools[k].name = name;
            }
            let src = self.source_index(k);
            self.custom_tools[src].smoothing = d.smoothing;
            self.custom_tools[k].note = text.note;
        }
    }
}

/// A blank name leaves the current name intact. Notes can be cleared and
/// count Unicode scalar values, while the name is limited by display width.
/// A name the user did not touch stays as it is: factory tools are shown
/// under a translated name, some longer than the limit, and lose their
/// identity (and the translation) as soon as anything else is stored.
struct ToolText {
    name: Option<String>,
    note: String,
}

impl ToolText {
    fn validated(name: &str, opened: &str, note: &str) -> Self {
        let changed = name.trim() != opened.trim();
        let name = super::fit_tool_name(name.trim());
        Self {
            name: (changed && !name.is_empty()).then_some(name),
            note: note.trim().chars().take(8).collect(),
        }
    }
}

struct ToolOptions {
    custom: bool,
    freehand: bool,
    level: bool,
}

fn allows_smoothing(role: Option<&ToolRole>) -> bool {
    !matches!(role, Some(ToolRole::Bucket(_) | ToolRole::Gradient(_)))
}

fn properties(
    ctx: &egui::Context,
    m: &t::Metrics,
    d: &mut ToolProps,
    title: &str,
    key: &str,
    options: ToolOptions,
) -> Option<Answer> {
    let q = |v: f32| (v * m.scale).round();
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
        m,
    );
    // the notes after the name boxes end inside the window too
    let notes = dlg::label_room(
        ctx,
        &[
            tr("（不超过 8 个半角字符或 4 个全角字符）"),
            tr("(显示在工具名下方)"),
        ],
        200.0,
        m,
    );
    let inherit = dlg::label_room(ctx, &[tr("继承")], 30.0, m);
    dlg::show(
        ctx,
        "sumi-tool-props",
        title,
        vec2(405.0 + e + notes, 376.0),
        true,
        m,
        |ui, c| {
            let x = c.min.x + q(99.0 + e);
            let lr = c.min.x + q(93.0 + e);
            let h = q(21.0);
            let rows = PropertyRows { c, m, x, lr, h };
            rows.identity(ui, d, key, options.custom);
            rows.stabilizer(ui, d, inherit, &options);
            rows.brush(ui, &mut d.draft);
            dlg::ok_cancel(ui, c, m)
        },
    )
}

struct PropertyRows<'a> {
    c: egui::Rect,
    m: &'a t::Metrics,
    x: f32,
    lr: f32,
    h: f32,
}

impl PropertyRows<'_> {
    fn label(&self, ui: &Ui, y: f32, label: &str) {
        dlg::label_right(ui, self.lr, self.c.min.y + y + self.h / 2.0, label, self.m);
    }

    fn identity(&self, ui: &mut Ui, d: &mut ToolProps, key: &str, custom: bool) {
        let Self { x, c, m, h, .. } = *self;
        let q = |v: f32| (v * m.scale).round();
        self.label(ui, q(13.0), tr("工具名："));
        let name_rect = r(x, c.min.y + q(13.0), q(84.0), h);
        if custom {
            dlg::focus_once(ui, Id::unique("tp-name"), d.name.chars().count());
            dlg::text_box(ui, name_rect, Id::unique("tp-name"), &mut d.name, false, m);
        } else {
            // Keep a real text box for built-ins but discard its edits.
            let mut n = d.name.clone();
            dlg::text_box(ui, name_rect, Id::unique("tp-name-ro"), &mut n, false, m);
        }
        paint::text_at(
            ui.painter(),
            x + q(90.0),
            c.min.y + q(13.0) + h / 2.0,
            tr("（不超过 8 个半角字符或 4 个全角字符）"),
            m.font,
            t::TEXT,
        );
        self.label(ui, q(42.0), tr("其他："));
        let note_rect = r(x, c.min.y + q(42.0), q(84.0), h);
        // A built-in tool has no line for a note under its name either.
        let mut shown = d.note.clone();
        let note = if custom { &mut d.note } else { &mut shown };
        dlg::text_box(ui, note_rect, Id::unique("tp-note"), note, false, m);
        paint::text_at(
            ui.painter(),
            x + q(90.0),
            c.min.y + q(42.0) + h / 2.0,
            tr("(显示在工具名下方)"),
            m.font,
            t::TEXT,
        );
        self.label(ui, q(71.0), tr("快捷键："));
        let kb = r(x, c.min.y + q(71.0), q(285.0), h);
        paint::sai_box(ui.painter(), kb, &paint::SUNKEN);
        paint::text_at(
            ui.painter(),
            kb.min.x + q(5.0),
            kb.center().y,
            key,
            m.font,
            t::TEXT_DISABLED,
        );
    }

    fn stabilizer(&self, ui: &mut Ui, d: &mut ToolProps, inherit: f32, options: &ToolOptions) {
        let Self { x, c, m, h, .. } = *self;
        let q = |v: f32| (v * m.scale).round();
        let b = &mut d.draft;
        self.label(ui, q(106.0), tr("手抖修正方式："));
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
            options.freehand,
            m,
        ) {
            b.details.stabilizer_mode = StabilizerMode::from_sai(i as u32);
        }
        self.label(ui, q(135.0), tr("手抖修正强度："));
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
            options.level,
            m,
        ) {
            d.smoothing = i.checked_sub(1);
        }
        let (response, _) = widgets::check_box(
            ui,
            pos2(x, c.min.y + q(163.0)),
            tr("曲线插值"),
            b.details.curve_interpolation,
            options.freehand,
            Id::unique("tp-curve"),
            m,
        );
        if response.clicked() && options.freehand {
            b.details.curve_interpolation = !b.details.curve_interpolation;
        }
    }

    fn brush(&self, ui: &mut Ui, b: &mut BrushParams) {
        let Self { x, lr, c, m, .. } = *self;
        let q = |v: f32| (v * m.scale).round();
        // sumi's own brush details (SAI keeps these elsewhere)
        let y0 = dlg::section(
            ui,
            c.min.x + q(7.0),
            c.max.x - q(7.0),
            c.min.y + q(188.0),
            tr("笔刷细节（sumi）"),
            m,
        ) + q(6.0);
        let bar = |ui: &mut Ui, y: f32, label: &str, id: &str, frac: f32, text: String| {
            dlg::label_right(ui, lr, y + q(8.0), label, m);
            widgets::value_bar(
                ui,
                r(x, y, q(200.0), q(17.0)),
                Id::unique(id),
                frac,
                &text,
                true,
                m,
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
        // Spacing above reaches 200%. Both of these bars stop at 100%.
        let percent = |ui: &mut Ui, y, label: &str, id: &str, value: &mut f32| {
            if let Some(f) = bar(ui, y, label, id, *value, format!("{:.0}%", *value * 100.0)) {
                *value = (f * 100.0).round() / 100.0;
            }
        };
        percent(
            ui,
            y0 + q(22.0),
            tr("锐利度："),
            "tp-sharp",
            &mut b.sharpness,
        );
        percent(ui, y0 + q(44.0), tr("浓度增强："), "tp-amp", &mut b.amplify);
        let (resp, _) = widgets::check_box(
            ui,
            pos2(x, y0 + q(68.0)),
            tr("旧版笔压（浓度）"),
            b.ver1_density,
            true,
            Id::unique("tp-ver1"),
            m,
        );
        if resp.clicked() {
            b.ver1_density = !b.ver1_density;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ToolText;

    #[test]
    fn empty_name_preserves_the_previous_one_but_note_can_clear() {
        let text = ToolText::validated("  ", "铅笔", "  ");
        assert_eq!(text.name, None);
        assert_eq!(text.note, "");
    }

    #[test]
    fn an_untouched_name_is_not_stored_even_when_it_is_over_the_limit() {
        for name in ["画布＋丙烯", "Canvas + Acrylic"] {
            assert_eq!(ToolText::validated(name, name, "").name, None);
        }
        let text = ToolText::validated("Canvas + Acrylic 2", "Canvas + Acrylic", "");
        assert_eq!(text.name.as_deref(), Some("Canvas +"));
    }

    #[test]
    fn name_counts_half_widths_and_note_counts_characters() {
        let text = ToolText::validated("  A工具名BC  ", "铅笔", "  一二三四五六七八九  ");
        assert_eq!(text.name.as_deref(), Some("A工具名B"));
        assert_eq!(text.note, "一二三四五六七八");
    }
}
