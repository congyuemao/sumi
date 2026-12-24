//! New canvas and its nested preset editor. The editor owns the whole
//! frame while open, so Enter cannot also accept the parent dialog.

use eframe::egui::{self, Id, Ui, vec2};
use sumi_core::{Color, Document, Editor};

use super::items;
use crate::app::{App, CanvasPresetEditor, NewDocDialog};
use crate::i18n::{tr, trf};
use crate::ui::config::CanvasPreset;
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::icons::Icons;
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets::{self, DropItem};

const LENGTH_UNITS: [&str; 4] = ["pixels", "mm", "cm", "inch"];
const DPI_UNITS: [&str; 2] = ["pixels/inch", "pixels/cm"];

fn to_unit(px: u32, unit: usize, dpi: f64) -> f64 {
    let inch = f64::from(px) / dpi.max(1.0);
    match unit {
        1 => inch * 25.4,
        2 => inch * 2.54,
        3 => inch,
        _ => f64::from(px),
    }
}

fn from_unit(v: f64, unit: usize, dpi: f64) -> u32 {
    let px = match unit {
        1 => v / 25.4 * dpi,
        2 => v / 2.54 * dpi,
        3 => v * dpi,
        _ => v,
    };
    px.round()
        .clamp(1.0, f64::from(sumi_core::document::MAX_SIDE)) as u32
}

fn print_size(w: u32, h: u32, dpi: f64) -> String {
    let mm = |p: u32| f64::from(p) / dpi.max(1.0) * 25.4;
    format!("{:.1}mm × {:.1}mm ({:.0} pixels/inch)", mm(w), mm(h), dpi)
}

impl App {
    /// A new document with SAI's new-canvas settings.
    pub fn new_document_named(
        &mut self,
        width: u32,
        height: u32,
        transparent: bool,
        dpi: f64,
        name: String,
    ) {
        let bg = (!transparent).then_some(Color::WHITE);
        match Document::new(width, height, bg) {
            Ok(mut doc) => {
                doc.resolution = (dpi / 2.54 * 65536.0)
                    .round()
                    .clamp(1.0, f64::from(u32::MAX)) as u32;
                self.install(Editor::new(doc), None, None);
                self.mark_saved();
                self.doc.doc_title = Some(name);
                self.status = trf(
                    "新画布 {width}×{height}",
                    &[("width", &width), ("height", &height)],
                );
            }
            Err(e) => self.status = format!("⚠ {}", crate::i18n::error_text(&e)),
        }
    }

    /// The new canvas dialog's preset editor on its first preset (the
    /// self-test's overflow report).
    pub(crate) fn edit_first_canvas_preset(&mut self) {
        let Some(preset) = self.ui_cfg.canvas_presets.first().cloned() else {
            return;
        };
        if let Some(d) = self.new_doc.as_mut() {
            d.preset_editor = Some(CanvasPresetEditor {
                index: Some(0),
                draft: preset,
                delete: false,
            });
        }
    }

    pub(super) fn new_doc_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.new_doc.take() else {
            return;
        };
        if let Some(mut edit) = d.preset_editor.take() {
            let presets = &mut self.ui_cfg.canvas_presets;
            let answer = canvas_preset_dialog(ctx, &self.metrics, presets, &mut edit);
            if edit.finish(answer, &mut d, presets) {
                dlg::reset_focus(ctx, &[Id::unique("cp-name")]);
            } else {
                d.preset_editor = Some(edit);
            }
            self.new_doc = Some(d);
            return;
        }
        let answer = new_canvas(
            ctx,
            &self.metrics,
            &mut d,
            &self.ui_cfg.canvas_presets,
            self.icons.as_ref(),
        );
        if answer.is_some() {
            dlg::reset_focus(ctx, &[Id::unique("nc-w")]);
        }
        match answer {
            Some(Answer::Ok) => {
                let name = if d.name.trim().is_empty() {
                    // Clearing the suggested name leaves the default name unnumbered.
                    trf("新建画布{n}", &[("n", &"")])
                } else {
                    d.name.trim().to_string()
                };
                self.new_document_named(d.width, d.height, d.transparent, d.dpi, name);
            }
            Some(Answer::Cancel) => {}
            None => self.new_doc = Some(d),
        }
    }
}

impl NewDocDialog {
    // Duplicates are allowed. Keep the current index if its size and
    // resolution still match, then try the first preset equal in both, in
    // display order.
    fn matching_preset(&self, presets: &[CanvasPreset]) -> Option<usize> {
        let matches = |p: &CanvasPreset| {
            p.width == self.width && p.height == self.height && (p.dpi - self.dpi).abs() < 0.0001
        };
        self.preset
            .filter(|&i| presets.get(i).is_some_and(matches))
            .or_else(|| presets.iter().position(matches))
    }
}

impl CanvasPresetEditor {
    /// Return true to close the editor. Validate again on keyboard OK.
    /// Deletion ignores the draft, even when a field is incomplete.
    fn finish(
        &mut self,
        answer: Option<Answer>,
        d: &mut NewDocDialog,
        presets: &mut Vec<CanvasPreset>,
    ) -> bool {
        match answer {
            Some(Answer::Ok) if self.delete => {
                if let Some(i) = self.index {
                    presets.remove(i);
                }
                d.preset = None;
            }
            Some(Answer::Ok) if self.draft.valid() => {
                self.draft.name = self.draft.name.trim().to_owned();
                let i = self.index.unwrap_or(presets.len());
                if self.index.is_none() {
                    presets.push(self.draft.clone());
                } else {
                    presets[i] = self.draft.clone();
                }
                d.apply_preset(i, &self.draft);
            }
            Some(Answer::Cancel) => {}
            Some(Answer::Ok) | None => return false,
        }
        true
    }
}

fn preset_items(presets: &[CanvasPreset]) -> Vec<DropItem> {
    presets
        .iter()
        .map(|p| DropItem::Text(p.name.clone()))
        .collect()
}

fn new_canvas(
    ctx: &egui::Context,
    m: &t::Metrics,
    d: &mut NewDocDialog,
    presets: &[CanvasPreset],
    icons: Option<&Icons>,
) -> Option<Answer> {
    let s = m.scale;
    let q = |v: f32| (v * s).round();
    let e = dlg::left_labels(
        ctx,
        &[
            tr("文件名："),
            tr("预设尺寸："),
            tr("宽度："),
            tr("高度："),
            tr("打印分辨率："),
            tr("背景："),
            tr("像素大小："),
            tr("打印尺寸："),
        ],
        84.0,
        m,
    );
    dlg::show(
        ctx,
        "sumi-new-canvas",
        tr("新建画布"),
        vec2(448.0 + e, 282.0),
        true,
        m,
        |ui, c| {
            let x = c.min.x + q(90.0 + e);
            let lr = c.min.x + q(84.0 + e);
            let h = q(21.0);
            let rows = CanvasRows { x, lr, h, c, m, e };
            rows.label(ui, q(14.0), tr("文件名："));
            dlg::text_box(
                ui,
                r(x, c.min.y + q(14.0), q(335.0), h),
                Id::unique("nc-name"),
                &mut d.name,
                false,
                m,
            );
            rows.presets(ui, d, presets, icons);
            rows.dimensions(ui, d);
            rows.background(ui, &mut d.transparent);
            let info_y = c.min.y + q(182.0);
            dlg::label_right(ui, lr, info_y, tr("像素大小："), m);
            paint::text_at(
                ui.painter(),
                x,
                info_y,
                &format!("{} × {}", d.width, d.height),
                m.font,
                t::TEXT,
            );
            dlg::label_right(ui, lr, info_y + q(16.0), tr("打印尺寸："), m);
            paint::text_at(
                ui.painter(),
                x,
                info_y + q(16.0),
                &print_size(d.width, d.height, d.dpi),
                m.font,
                t::TEXT,
            );
            dlg::ok_cancel(ui, c, m)
        },
    )
}

struct CanvasRows<'a> {
    x: f32,
    lr: f32,
    h: f32,
    c: egui::Rect,
    m: &'a t::Metrics,
    e: f32,
}

impl CanvasRows<'_> {
    fn label(&self, ui: &Ui, y: f32, text: &str) {
        dlg::label_right(ui, self.lr, self.c.min.y + y + self.h / 2.0, text, self.m);
    }

    fn presets(
        &self,
        ui: &mut Ui,
        d: &mut NewDocDialog,
        presets: &[CanvasPreset],
        icons: Option<&Icons>,
    ) {
        let Self { x, h, c, m, e, .. } = *self;
        let q = |v: f32| (v * m.scale).round();
        self.label(ui, q(41.0), tr("预设尺寸："));
        // Adapted from GrazySAI paint-app/main.rs at 0dece6ff (MIT,
        // Copyright (c) 2026 grazyping). Sumi also stores preset DPI.
        let list = preset_items(presets);
        // The edit button below prefers this pre-combo match, even when
        // the combo has just installed another draft.
        let cur = d.matching_preset(presets);
        let shown = cur.map_or(tr("（自定义）"), |i| presets[i].name.as_str());
        if let Some(i) = widgets::combo(
            ui,
            r(x, c.min.y + q(41.0), q(285.0), h),
            Id::unique("nc-preset"),
            shown,
            &list,
            cur,
            !presets.is_empty(),
            m,
        ) {
            d.apply_preset(i, &presets[i]);
        }
        let tool = r(c.min.x + q(379.0 + e), c.min.y + q(41.0), h, h);
        if let Some(icons) = icons
            && widgets::dark_icon_button(
                ui,
                icons,
                tool,
                crate::ui::icons::Icon::ToolOptions,
                !presets.is_empty(),
                Id::unique("nc-edit"),
            )
            .on_hover_text(tr("编辑预设尺寸"))
            .clicked()
            && !presets.is_empty()
        {
            let i = cur.or(d.preset).filter(|&i| i < presets.len()).unwrap_or(0);
            d.preset_editor = Some(CanvasPresetEditor {
                index: Some(i),
                draft: presets[i].clone(),
                delete: false,
            });
        }
        if widgets::dark_glyph_button(
            ui,
            r(c.min.x + q(404.0 + e), c.min.y + q(41.0), h, h),
            widgets::Glyph::Plus,
            true,
            Id::unique("nc-plus"),
        )
        .on_hover_text(tr("登记新的预设尺寸"))
        .clicked()
        {
            d.preset_editor = Some(CanvasPresetEditor {
                index: None,
                delete: false,
                draft: CanvasPreset {
                    name: format!("{} × {} - {:.0}ppi", d.width, d.height, d.dpi),
                    width: d.width,
                    height: d.height,
                    dpi: d.dpi,
                },
            });
        }
    }

    fn dimensions(&self, ui: &mut Ui, d: &mut NewDocDialog) {
        let Self { x, h, c, m, e, .. } = *self;
        let q = |v: f32| (v * m.scale).round();
        for (y, id, title, side) in [
            (68.0, "nc-w", tr("宽度："), &mut d.width),
            (92.0, "nc-h", tr("高度："), &mut d.height),
        ] {
            self.label(ui, q(y), title);
            let shown = to_unit(*side, d.unit, d.dpi);
            if id == "nc-w" {
                dlg::focus_once(ui, Id::unique(id), shown.to_string().len());
            }
            if let Some(v) = dlg::number_box(
                ui,
                r(x, c.min.y + q(y), q(124.0), h),
                Id::unique(id),
                shown,
                if d.unit == 0 { 0 } else { 1 },
                m,
            ) {
                *side = from_unit(v, d.unit, d.dpi);
            }
        }
        // Convert typed lengths using the old DPI before drawing either
        // selector. Editing the DPI itself leaves pixel dimensions alone.
        if let Some(i) = widgets::combo(
            ui,
            r(c.min.x + q(218.0 + e), c.min.y + q(80.0), q(104.0), h),
            Id::unique("nc-unit"),
            LENGTH_UNITS[d.unit],
            &items(&LENGTH_UNITS),
            Some(d.unit),
            true,
            m,
        ) {
            d.unit = i;
        }
        self.label(ui, q(119.0), tr("打印分辨率："));
        let dpi_shown = if d.dpi_unit == 1 { d.dpi / 2.54 } else { d.dpi };
        if let Some(v) = dlg::number_box(
            ui,
            r(x, c.min.y + q(119.0), q(124.0), h),
            Id::unique("nc-dpi"),
            dpi_shown,
            0,
            m,
        ) {
            d.dpi = (if d.dpi_unit == 1 { v * 2.54 } else { v }).clamp(1.0, 10000.0);
        }
        if let Some(i) = widgets::combo(
            ui,
            r(c.min.x + q(218.0 + e), c.min.y + q(119.0), q(104.0), h),
            Id::unique("nc-dpi-unit"),
            DPI_UNITS[d.dpi_unit],
            &items(&DPI_UNITS),
            Some(d.dpi_unit),
            true,
            m,
        ) {
            d.dpi_unit = i;
        }
    }

    fn background(&self, ui: &mut Ui, transparent: &mut bool) {
        let Self { x, h, c, m, e, .. } = *self;
        let q = |v: f32| (v * m.scale).round();
        self.label(ui, q(146.0), tr("背景："));
        let bgs = [tr("白"), tr("透明")];
        let bi = usize::from(*transparent);
        if let Some(i) = widgets::combo(
            ui,
            r(x, c.min.y + q(146.0), q(124.0), h),
            Id::unique("nc-bg"),
            bgs[bi],
            &items(&bgs),
            Some(bi),
            true,
            m,
        ) {
            *transparent = i == 1;
        }
        let cb = r(c.min.x + q(218.0 + e), c.min.y + q(146.0), q(34.0), h);
        paint::sai_box(ui.painter(), cb, &paint::SUNKEN);
        paint::fill(ui.painter(), cb.shrink(2.0), egui::Color32::from_gray(0x80));
    }
}

/// Both preset buttons in the new-canvas dialog open this editor, as in SAI 2.
/// Sumi keeps changes in a draft until the user accepts them.
fn canvas_preset_dialog(
    ctx: &egui::Context,
    m: &t::Metrics,
    presets: &[CanvasPreset],
    edit: &mut CanvasPresetEditor,
) -> Option<Answer> {
    let q = |v: f32| (v * m.scale).round();
    let adding = edit.index.is_none();
    let title = if adding {
        tr("登记新的预设尺寸")
    } else {
        tr("编辑预设尺寸")
    };
    let e = dlg::left_labels(
        ctx,
        &[
            tr("预设尺寸："),
            tr("预设尺寸名："),
            tr("宽度（像素）："),
            tr("高度（像素）："),
            tr("分辨率："),
        ],
        90.0,
        m,
    );
    // the delete button grows with its longer label
    let bw = 80.0 + dlg::label_room(ctx, &[tr("撤销删除"), tr("删除预设")], 66.0, m);
    dlg::show(
        ctx,
        "sumi-canvas-preset",
        title,
        vec2(370.0 + e, 238.0),
        true,
        m,
        |ui, c| {
            let at = |x, y, w| r(c.min.x + q(x), c.min.y + q(y), q(w), q(21.0));
            if let Some(i) = edit.index {
                let list = preset_items(presets);
                // The editor rounds the label centre in one step. The
                // parent uses half the rounded field height instead.
                preset_label(ui, c, m, e, 10.0, tr("预设尺寸："));
                if let Some(j) = widgets::combo(
                    ui,
                    at(96.0 + e, 10.0, 250.0),
                    Id::unique("cp-choose"),
                    &presets[i].name,
                    &list,
                    Some(i),
                    true,
                    m,
                ) {
                    edit.delete = false;
                    edit.index = Some(j);
                    edit.draft = presets[j].clone();
                }
            }
            if edit.delete {
                paint::text_at(
                    ui.painter(),
                    c.min.x + q(18.0),
                    c.min.y + q(80.0),
                    tr("确定后将删除所选预设。"),
                    m.font,
                    t::TEXT,
                );
            } else {
                preset_fields(ui, c, m, e, &mut edit.draft);
            }
            if !adding
                && dlg::text_button(
                    ui,
                    at(96.0 + e, 145.0, bw),
                    if edit.delete {
                        tr("撤销删除")
                    } else {
                        tr("删除预设")
                    },
                    true,
                    Id::unique("cp-delete"),
                    m,
                )
            {
                edit.delete = !edit.delete;
            }
            match dlg::footer(
                ui,
                c,
                m,
                &[
                    (tr("确定"), edit.delete || edit.draft.valid()),
                    (tr("取消"), true),
                ],
            ) {
                Some(0) => Some(Answer::Ok),
                Some(_) => Some(Answer::Cancel),
                None => None,
            }
        },
    )
}

fn preset_label(ui: &Ui, c: egui::Rect, m: &t::Metrics, e: f32, y: f32, text: &str) {
    let q = |v: f32| (v * m.scale).round();
    dlg::label_right(ui, c.min.x + q(90.0 + e), c.min.y + q(y + 10.5), text, m);
}

fn preset_fields(ui: &mut Ui, c: egui::Rect, m: &t::Metrics, e: f32, draft: &mut CanvasPreset) {
    let q = |v: f32| (v * m.scale).round();
    let at = |x, y, w| r(c.min.x + q(x), c.min.y + q(y), q(w), q(21.0));
    preset_label(ui, c, m, e, 37.0, tr("预设尺寸名："));
    dlg::focus_once(ui, Id::unique("cp-name"), draft.name.chars().count());
    dlg::text_box(
        ui,
        at(96.0 + e, 37.0, 250.0),
        Id::unique("cp-name"),
        &mut draft.name,
        false,
        m,
    );
    for (y, title, id, side) in [
        (64.0, tr("宽度（像素）："), "cp-width", &mut draft.width),
        (91.0, tr("高度（像素）："), "cp-height", &mut draft.height),
    ] {
        preset_label(ui, c, m, e, y, title);
        if let Some(v) = dlg::number_box(
            ui,
            at(96.0 + e, y, 124.0),
            Id::unique(id),
            f64::from(*side),
            0,
            m,
        ) {
            *side = v.round() as u32;
        }
    }
    preset_label(ui, c, m, e, 118.0, tr("分辨率："));
    if let Some(v) = dlg::number_box(
        ui,
        at(96.0 + e, 118.0, 124.0),
        Id::unique("cp-dpi"),
        draft.dpi,
        3,
        m,
    ) {
        draft.dpi = v;
    }
    paint::text_at(
        ui.painter(),
        c.min.x + q(226.0 + e),
        c.min.y + q(128.5),
        tr("像素/英寸"),
        m.font,
        t::TEXT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset() -> CanvasPreset {
        CanvasPreset {
            name: " Square ".into(),
            width: 50,
            height: 50,
            dpi: 96.0,
        }
    }

    #[test]
    fn matching_prefers_the_last_choice_among_duplicates() {
        let doc = Document::new(1, 1, None).unwrap();
        let mut d = NewDocDialog::from_doc(&doc, String::new());
        let mut presets = [preset(), preset()];
        d.apply_preset(1, &presets[1]);
        assert_eq!(d.matching_preset(&presets), Some(1));
        presets[1].dpi += 0.001;
        assert_eq!(d.matching_preset(&presets), Some(0));
        d.width += 1;
        assert_eq!(d.matching_preset(&presets), None);
    }

    #[test]
    fn an_invalid_preset_stays_open_unless_cancelled_or_deleted() {
        let doc = Document::new(1, 1, None).unwrap();
        let mut d = NewDocDialog::from_doc(&doc, String::new());
        let mut presets = vec![];
        let mut edit = CanvasPresetEditor {
            index: None,
            draft: preset(),
            delete: false,
        };
        assert!(edit.finish(Some(Answer::Ok), &mut d, &mut presets));
        assert_eq!(presets[0].name, "Square");
        assert_eq!(d.preset, Some(0));
        edit.index = Some(0);
        edit.draft.name.clear();
        assert!(!edit.finish(Some(Answer::Ok), &mut d, &mut presets));
        assert!(edit.finish(Some(Answer::Cancel), &mut d, &mut presets));
        assert_eq!(presets[0].name, "Square");
        edit.delete = true;
        assert!(edit.finish(Some(Answer::Ok), &mut d, &mut presets));
        assert!(presets.is_empty());
        assert_eq!(d.preset, None);
        assert_eq!((d.width, d.height), (50, 50));
    }
}
