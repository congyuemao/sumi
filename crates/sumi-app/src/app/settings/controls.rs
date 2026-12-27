//! A row paints onto the existing page Ui. Only the number and path rows
//! need the draft's persistent edit buffers as well as its configuration.

use super::{Key, SettingsDialog, bool_field, number_spec};
use crate::i18n::{LanguageSetting, tr};
use crate::ui::config::UiConfig;
use crate::ui::dialog as dlg;
use crate::ui::paint::{self, BoxStyle, r};
use crate::ui::theme::{self as t, Metrics};
use crate::ui::widgets;
use eframe::egui::{Color32, Id, Rect, Ui, pos2};
use sumi_core::parallelism::CpuAssignment;

/// Absolute coordinates and the table-derived ID of a single control.
/// Each method returns the next y so wrapped rows can move the next item.
#[derive(Clone, Copy)]
pub(super) struct Row<'a> {
    pub id: Id,
    pub x: f32,
    pub y: f32,
    pub right: f32,
    pub m: &'a Metrics,
}

impl Row<'_> {
    pub(super) fn checkbox(
        self,
        ui: &mut Ui,
        config: &mut UiConfig,
        label: &str,
        on: bool,
        key: Option<Key>,
    ) -> f32 {
        let Self { id, x, y, right, m } = self;
        let q = |v: f32| (v * m.scale).round();
        let id = if key == Some(Key::Ver1StrokeTaper) {
            Id::unique("settings-ver1-taper")
        } else {
            id
        };
        let value = key.and_then(|key| bool_field(config, key));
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
        y + q(27.0).max(size.y + q(12.0))
    }

    pub(super) fn radio(
        self,
        ui: &mut Ui,
        config: &mut UiConfig,
        label: &str,
        on: bool,
        bold: bool,
        key: Option<Key>,
    ) -> f32 {
        let Self { id, x, y, right, m } = self;
        let q = |v: f32| (v * m.scale).round();
        let enabled = key.is_some();
        let on = if let Some(Key::Scale(scale)) = key {
            config.scale == scale
        } else if let Some(Key::Rendering(rendering)) = key {
            config.rendering == rendering
        } else if let Some(Key::Priority(priority)) = key {
            config.process_priority == priority
        } else if let Some(Key::Cpu(assignment)) = key {
            config.cpu_assignment == assignment
        } else if let Some(Key::TabletApi(api)) = key {
            config.tablet_api == api
        } else {
            on
        };
        let mut radio_h = 0.0;
        if bold {
            // Bold entries have a separately painted label and no write-back.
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
            if clicked {
                match key {
                    Some(Key::Scale(scale)) => config.scale = scale,
                    Some(Key::Rendering(rendering)) => config.rendering = rendering,
                    Some(Key::Priority(priority)) => config.process_priority = priority,
                    Some(Key::Cpu(assignment)) => config.cpu_assignment = assignment,
                    Some(Key::TabletApi(api)) => config.tablet_api = api,
                    _ => {}
                }
            }
        }
        y + q(25.0).max(radio_h + q(8.0))
    }

    pub(super) fn number(
        self,
        ui: &mut Ui,
        d: &mut SettingsDialog,
        label: &str,
        value: &str,
        unit: &str,
        key: Option<Key>,
    ) -> f32 {
        let Self {
            id,
            x,
            mut y,
            right,
            m,
        } = self;
        let q = |v: f32| (v * m.scale).round();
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
            edit_number(ui, d, key, id.with("text"), bx, m);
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
        y + q(27.0)
    }

    pub(super) fn mouse(self, ui: &mut Ui, config: &mut UiConfig, legacy_coordinates: bool) -> f32 {
        let Self { id, x, y, m, .. } = self;
        let q = |v: f32| (v * m.scale).round();
        let (pen, w1) = dlg::radio(
            ui,
            pos2(x, y),
            tr("手写笔模式"),
            !config.tablet_mouse_mode,
            legacy_coordinates,
            id.with(1),
            m,
        );
        let x2 = x + w1 + q(9.0);
        let (mouse, w2) = dlg::radio(
            ui,
            pos2(x2, y),
            tr("鼠标模式"),
            config.tablet_mouse_mode,
            legacy_coordinates,
            id.with(2),
            m,
        );
        if pen || mouse {
            config.tablet_mouse_mode = mouse;
        }
        // The speed slider sees a mode change made just above in this frame.
        let speed_enabled = legacy_coordinates && config.tablet_mouse_mode;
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
        let speed = config.tablet_mouse_speed.clamp(20, 200);
        if let Some(fraction) = widgets::value_bar(
            ui,
            r(x3 + lw + q(4.0), y - 1.0, q(184.0), q(19.0)),
            id.with(3),
            f32::from(speed - 20) / 180.0,
            &format!("{speed}%"),
            speed_enabled,
            m,
        ) {
            config.tablet_mouse_speed = (20.0 + fraction * 180.0).round() as u16;
        }
        y + q(27.0)
    }

    pub(super) fn language(self, ui: &mut Ui, config: &mut UiConfig) -> f32 {
        let Self { id, x, y, m, .. } = self;
        let q = |v: f32| (v * m.scale).round();
        let choices: Vec<LanguageSetting> = LanguageSetting::choices().collect();
        let items: Vec<widgets::DropItem> = choices
            .iter()
            .map(|c| widgets::DropItem::Text(c.label().into()))
            .collect();
        let selected = choices.iter().position(|&c| c == config.language);
        let rect = r(x, y, q(220.0), q(19.0));
        if let Some(i) = widgets::combo(
            ui,
            rect,
            id,
            config.language.label(),
            &items,
            selected,
            true,
            m,
        ) && let Some(&choice) = choices.get(i)
        {
            config.language = choice;
        }
        y + q(27.0)
    }

    pub(super) fn worker_limit(
        self,
        ui: &mut Ui,
        config: &mut UiConfig,
        label: &str,
        unit: &str,
    ) -> f32 {
        let Self { id, x, y, m, .. } = self;
        let q = |v: f32| (v * m.scale).round();
        let lw = paint::text_width(ui.ctx(), label, m.font);
        // SAI 2 enables and applies the core count only when the system
        // assigns the processors.
        let enabled = config.cpu_assignment == CpuAssignment::System;
        let color = if enabled { t::TEXT } else { t::TEXT_DISABLED };
        paint::text_at(ui.painter(), x, y + q(19.0) / 2.0, label, m.font, color);
        let cores = sumi_core::parallelism::available();
        let selected = if config.cpu_cores == 0 {
            cores
        } else {
            config.cpu_cores.min(cores)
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
            config.cpu_cores = ((fraction * cores as f32).round() as usize).clamp(1, cores);
        }
        paint::text_at(
            ui.painter(),
            bar.max.x + q(4.0),
            bar.center().y,
            unit,
            m.font,
            color,
        );
        y + q(27.0)
    }

    pub(super) fn path(
        self,
        ui: &mut Ui,
        d: &mut SettingsDialog,
        label: &str,
        browse: bool,
        view: Rect,
        data_dir: &str,
    ) -> f32 {
        let Self { id, x, y, m, .. } = self;
        let q = |v: f32| (v * m.scale).round();
        let h = q(21.0);
        // the wider of the two labels (they line up their boxes)
        let lw = paint::text_width(ui.ctx(), tr("当前存储位置："), m.font).max(paint::text_width(
            ui.ctx(),
            tr("新的存储位置："),
            m.font,
        ));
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
                d.config.pending_history_directory =
                    (!text.trim().is_empty()).then(|| std::path::PathBuf::from(text.trim()));
            }
            let button = r(bx.max.x + q(4.0), y, q(24.0), h);
            if dlg::text_button(ui, button, "…", true, id.with("browse"), m) {
                let mut picker =
                    crate::ui::file_dialog::new().set_title(tr("选择历史记录存储位置"));
                if let Some(path) = &d.config.pending_history_directory {
                    picker = picker.set_directory(path);
                }
                if let Some(path) = picker.pick_folder() {
                    *text = path.display().to_string();
                    d.config.pending_history_directory = Some(path);
                }
            }
        } else {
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
        }
        y + q(30.0)
    }
}

fn edit_number(ui: &mut Ui, d: &mut SettingsDialog, key: Key, tid: Id, bx: Rect, m: &Metrics) {
    let spec = number_spec(key);
    let value = spec.map_or(0.0, |n| (n.get)(&d.config));
    // Do not replace partial input with a rounded value while typing.
    let focused = ui.memory(|mem| mem.has_focus(tid));
    let text = d.text.entry(tid).or_default();
    if !focused {
        *text = format!("{value:.0}");
    }
    let resp = dlg::text_box(ui, bx, tid, text, true, m);
    if resp.changed()
        && let Some(n) = spec
    {
        n.edit(&mut d.config, text);
    }
}
