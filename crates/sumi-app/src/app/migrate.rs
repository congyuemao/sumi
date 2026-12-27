//! First-run setup and the same importer opened from Settings.
use std::path::Path;

use eframe::egui::{self, Id, Rect, Ui, pos2, vec2};

use super::App;
use super::migrate_import::{ImportPlan, SourceVersion, discover};
use super::migrate_v1::LegacyInput;
use crate::i18n::{tr, trf};
use crate::ui::config::UiConfig;
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::theme::Metrics;
use crate::ui::widgets;

pub(crate) struct MigrationDialog {
    pub(super) first_run: bool,
    version: Option<SourceVersion>,
    source: String,
    materials: String,
    legacy: bool,
    stage: Stage,
    error: String,
}

enum Stage {
    Choose,
    Review(Option<Box<ImportPlan>>),
    // Applying a plan adds tools. A settings write can be retried independently.
    Save { message: String },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct PendingSettings {
    keys: bool,
    pub(super) ui: bool,
}

impl PendingSettings {
    fn save(
        &mut self,
        keys: &crate::keymap::Keymap,
        ui: &UiConfig,
        saved: &mut UiConfig,
        path: &Path,
    ) -> std::io::Result<()> {
        let keys_result = if self.keys {
            keys.save(&path.with_file_name("keys.json"))
                .map(|()| self.keys = false)
        } else {
            Ok(())
        };
        if self.ui {
            ui.save(path)?;
            saved.clone_from(ui);
            self.ui = false;
        }
        keys_result
    }
}

fn has_files_or_bindings(plan: &ImportPlan) -> bool {
    !plan.tools.is_empty() || !plan.materials.is_empty() || !plan.shortcuts.is_empty()
}

impl LegacyInput {
    fn apply_live(self, cfg: &mut UiConfig, tablet: &mut crate::tablet::Tablet) {
        self.apply_to(cfg);
        tablet.configure(
            cfg.tablet_mouse_mode,
            cfg.tablet_mouse_speed,
            cfg.min_pressure,
        );
    }

    fn apply_to(self, cfg: &mut UiConfig) {
        if let Some(on) = self.spring_tool {
            cfg.spring_tool = on;
        }
        if let Some(on) = self.spring_drag {
            cfg.spring_drag = on;
        }
        if let Some(ms) = self.spring_min_ms {
            cfg.spring_min_ms = ms;
        }
        if let Some(ms) = self.modifier_suppress_ms {
            cfg.modifier_suppress_ms = ms;
        }
        if let Some(percent) = self.min_pressure_percent {
            cfg.min_pressure = percent as f32 / 100.0;
        }
        if let Some(px) = self.move_distance {
            cfg.move_distance = px;
        }
        if let Some(px) = self.zoom_distance {
            cfg.zoom_distance = px;
        }
        if let Some(merged) = self.pick_merged {
            cfg.initial_pick_merged = merged;
        }
    }
}

pub(super) enum MigrationOutcome {
    Open,
    Close,
}

impl MigrationDialog {
    pub(super) fn new(first_run: bool) -> Self {
        Self {
            first_run,
            version: None,
            source: String::new(),
            materials: String::new(),
            legacy: false,
            stage: Stage::Choose,
            error: String::new(),
        }
    }

    fn choose(&mut self, ui: &mut Ui, m: &Metrics) {
        ui.label(tr("选择要继承的设置"));
        for (value, label, id) in [
            (None, tr("不继承设置"), "migrate-none"),
            (
                Some(SourceVersion::Ver1),
                tr("继承 SAI Ver.1(Ver.1.0.2 或更新) 的设置"),
                "migrate-ver1",
            ),
            (
                Some(SourceVersion::Ver2),
                tr("继承 SAI Ver.2 2015-04-24～2019-08-12 进度报告版的设置"),
                "migrate-ver2",
            ),
        ] {
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 21.0 * m.scale));
            if dlg::radio(
                ui,
                rect.min,
                label,
                self.version == value,
                true,
                Id::unique(id),
                m,
            )
            .0 && self.version != value
            {
                self.version = value;
                self.source = value
                    .and_then(discover)
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.materials.clear();
                self.error.clear();
            }
        }
        ui.separator();
        if let Some(version) = self.version {
            let title = match version {
                SourceVersion::Ver1 => tr("SAI Ver.1 安装目录"),
                SourceVersion::Ver2 => tr("SAI Ver.2 设置目录"),
            };
            folder_row(ui, title, &mut self.source, "migrate-source", m);
            if self.source.trim().is_empty() {
                ui.colored_label(
                    dlg::NOTE,
                    tr("请选择包含旧设置的目录。只还原操作习惯时可留空并勾选下方选项。"),
                );
            }
            if version == SourceVersion::Ver2 {
                folder_row(
                    ui,
                    tr("旧版安装目录（素材，可选）"),
                    &mut self.materials,
                    "migrate-materials",
                    m,
                );
                ui.label(tr(
                    "可从 settings2.ssd 读取工具和全局快捷键，也可读取独立工具文件和笔刷素材。",
                ));
            } else {
                ui.label(tr("可继承支持的工具和笔刷素材。选择本机安装目录时也可继承输入设置，最小笔压支持 0～50%。"));
            }
        }
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 20.0 * m.scale));
        let enabled = self.version.is_some();
        let (response, _) = widgets::check_box(
            ui,
            rect.min,
            tr("尽可能还原从Ver.1 升级到 Ver.2 后被改动的行为和操作"),
            enabled && self.legacy,
            enabled,
            Id::unique("migrate-legacy"),
            m,
        );
        if enabled && response.clicked() {
            self.legacy = !self.legacy;
        }
    }

    fn review(&self, ui: &mut Ui, plan: Option<&ImportPlan>) {
        if let Some(plan) = plan {
            if !self.source.trim().is_empty() {
                ui.label(trf("设置目录　{path}", &[("path", &self.source)]));
            }
            if !self.materials.is_empty() {
                ui.label(trf("素材目录　{path}", &[("path", &self.materials)]));
            }
            ui.separator();
            ui.label(tr(
                "确认后，工具会加入 sumi 的工具组，素材会复制到 sumi 的素材目录。源目录始终只读。",
            ));
            for (label, items) in [
                (trf("工具（{n}）", &[("n", &plan.tools.len())]), &plan.tools),
                (
                    trf("快捷键（{n}）", &[("n", &plan.shortcuts.len())]),
                    &plan.shortcuts,
                ),
                (
                    trf("素材（{n}）", &[("n", &plan.materials.len())]),
                    &plan.materials,
                ),
            ] {
                ui.strong(label);
                for name in items {
                    ui.label(name);
                }
            }
            for warning in &plan.warnings {
                ui.colored_label(dlg::SECTION, warning);
            }
        }
        if self.legacy {
            ui.separator();
            ui.strong(tr("还原 Ver.1 操作"));
            ui.label(tr(
                "启用选择工具的快捷键变换操作（250 毫秒）；组合键后抑制修饰键拖动 300 毫秒。",
            ));
            ui.label(tr("启用反向滚轮缩放及 Ver.1 视图滚动范围。"));
            ui.label(tr("手抖修正为 1～15 时，画笔笔画的出入锋与 Ver.1 一致。"));
        }
        if let Some(input) = plan
            .map(|p| p.input)
            .filter(|i| *i != LegacyInput::default())
        {
            ui.separator();
            ui.strong(tr("本机 SAI Ver.1 用户设置（优先使用已保存的值）"));
            if let Some(on) = input.spring_tool {
                ui.label(if on {
                    tr("选择工具的快捷键变换操作：开")
                } else {
                    tr("选择工具的快捷键变换操作：关")
                });
            }
            if let Some(ms) = input.spring_min_ms {
                ui.label(trf("最短按键时间：{ms} 毫秒", &[("ms", &ms)]));
            }
            if let Some(on) = input.spring_drag {
                ui.label(if on {
                    tr("按住快捷键时拖动即临时切换：开")
                } else {
                    tr("按住快捷键时拖动即临时切换：关")
                });
            }
            if let Some(percent) = input.min_pressure_percent {
                ui.label(trf("最小笔压：{percent}%", &[("percent", &percent)]));
            }
            if let Some(ms) = input.modifier_suppress_ms {
                ui.label(trf("组合键后抑制修饰键拖动：{ms} 毫秒", &[("ms", &ms)]));
            }
            if let Some(px) = input.move_distance {
                ui.label(trf("移动拖动生效距离：{px} px", &[("px", &px)]));
            }
            if let Some(px) = input.zoom_distance {
                ui.label(trf("缩放拖动生效距离：{px} px", &[("px", &px)]));
            }
            if let Some(on) = input.layer_auto_select {
                ui.label(if on {
                    tr("Ctrl＋单击选择图层：开")
                } else {
                    tr("Ctrl＋单击选择图层：关")
                });
            }
            if let Some(level) = input.stabilizer {
                ui.label(trf("手抖修正：{level}", &[("level", &level)]));
            }
            if let Some(merged) = input.pick_merged {
                ui.label(if merged {
                    tr("吸管启动时取样：拼合图像")
                } else {
                    tr("吸管启动时取样：当前图层")
                });
            }
        }
    }
}

fn folder_row(ui: &mut Ui, label: &str, text: &mut String, id: &str, m: &Metrics) {
    ui.label(label);
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 22.0 * m.scale));
    let split = row.max.x - 78.0 * m.scale;
    let edit = Rect::from_min_max(row.min, pos2(split - 5.0 * m.scale, row.max.y));
    dlg::text_box(ui, edit, Id::unique(id), text, false, m);
    let button = Rect::from_min_max(pos2(split, row.min.y), row.max);
    if dlg::text_button(
        ui,
        button,
        tr("选择目录…"),
        true,
        Id::unique((id, "browse")),
        m,
    ) && let Some(path) = crate::ui::file_dialog::new().set_title(label).pick_folder()
    {
        *text = path.display().to_string();
    }
}

impl App {
    // A confirmed import can outlive both dialogs: `App::pending_settings`
    // keeps the settings writes still outstanding until they succeed or
    // sumi exits.
    pub(super) fn pending_migration_settings(&self) -> PendingSettings {
        self.pending_settings
    }

    pub(super) fn clear_migration_settings_retry(&mut self) {
        self.pending_settings = PendingSettings::default();
    }

    fn mark_migration_settings(&mut self, keys_changed: bool) {
        self.pending_settings.keys |= keys_changed;
        self.pending_settings.ui = true;
    }

    pub(super) fn retry_migration_settings(&mut self) -> std::io::Result<()> {
        let mut pending = self.pending_settings;
        let result = pending.save(
            &self.keymap,
            &self.ui_cfg,
            &mut self.ui_cfg_saved,
            &self.ui_cfg_path,
        );
        self.pending_settings = pending;
        result
    }

    pub(super) fn migration_dialog(
        &mut self,
        ctx: &egui::Context,
        dialog: &mut MigrationDialog,
        settings_draft: &mut UiConfig,
    ) -> MigrationOutcome {
        let m = self.metrics;
        let size = (ctx.content_rect().size() - vec2(16.0, 16.0)) / m.scale;
        let size = size.min(vec2(650.0, 480.0));
        let choosing = matches!(dialog.stage, Stage::Choose);
        let saving = matches!(dialog.stage, Stage::Save { .. });
        let title = if choosing {
            tr("继承旧版设置")
        } else {
            tr("确认继承设置")
        };
        let accept = match dialog.stage {
            Stage::Choose if dialog.version.is_none() => tr("完成"),
            Stage::Choose => tr("预览"),
            Stage::Review(_) => tr("确认导入"),
            Stage::Save { .. } => tr("重试保存"),
        };
        let can_confirm = !matches!(&dialog.stage, Stage::Review(Some(p)) if !has_files_or_bindings(p) && p.input == LegacyInput::default() && !dialog.legacy);
        let mut back = false;
        let mut clicked_ok = false;
        let answer = dlg::show(ctx, "sumi-migration", title, size, true, &m, |ui, c| {
            let body = Rect::from_min_max(
                c.min + vec2(12.0, 8.0) * m.scale,
                c.max - vec2(12.0, 40.0) * m.scale,
            );
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
            child.set_clip_rect(body);
            egui::ScrollArea::vertical()
                .id_salt(("migration", choosing, saving))
                .show(&mut child, |ui| {
                    match &dialog.stage {
                        Stage::Choose => dialog.choose(ui, &m),
                        Stage::Review(plan) => dialog.review(ui, plan.as_deref()),
                        Stage::Save { message, .. } => {
                            ui.label(message);
                        }
                    }
                    if !dialog.error.is_empty() {
                        ui.colored_label(dlg::SECTION, &dialog.error);
                    }
                });
            let buttons: &[(&str, bool)] = if choosing || saving {
                &[
                    (accept, true),
                    (if saving { tr("关闭") } else { tr("取消") }, true),
                ]
            } else {
                &[
                    (tr("返回"), true),
                    (accept, can_confirm),
                    (tr("取消"), true),
                ]
            };
            let index = dlg::footer(ui, c, &m, buttons)?;
            if index == buttons.len() - 1 {
                return Some(Answer::Cancel);
            }
            back = buttons.len() == 3 && index == 0;
            clicked_ok = !back;
            Some(Answer::Ok)
        });
        if answer == Some(Answer::Cancel) {
            if saving && self.pending_migration_settings() != PendingSettings::default() {
                self.status = tr("设置尚未全部写入，将继续自动重试保存。").into();
            }
            return MigrationOutcome::Close;
        }
        if back {
            dialog.stage = Stage::Choose;
            dialog.error.clear();
            return MigrationOutcome::Open;
        }
        // Holding Enter on Preview must never confirm the resulting import.
        if !can_confirm
            || answer != Some(Answer::Ok)
            || (!clicked_ok
                && ctx.input(|i| {
                    i.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::Key {
                                key: egui::Key::Enter,
                                repeat: true,
                                ..
                            }
                        )
                    })
                }))
        {
            return MigrationOutcome::Open;
        }
        dialog.error.clear();
        match &dialog.stage {
            Stage::Choose => {
                if let Some(version) = dialog.version {
                    let materials = dialog.materials.trim();
                    let source = dialog.source.trim();
                    let source = if source.is_empty() { materials } else { source };
                    if source.is_empty() {
                        if dialog.legacy {
                            dialog.stage = Stage::Review(None);
                        } else {
                            dialog.error = tr("未找到设置目录。请选择目录后再预览。").into();
                        }
                    } else {
                        match self.preview_migration(
                            version,
                            Path::new(source),
                            (!materials.is_empty() && source != materials)
                                .then(|| Path::new(materials)),
                        ) {
                            Ok(plan) => dialog.stage = Stage::Review(Some(Box::new(plan))),
                            Err(error) => dialog.error = error,
                        }
                    }
                    return MigrationOutcome::Open;
                }
                if !dialog.first_run {
                    return MigrationOutcome::Close;
                }
                self.mark_migration_settings(false);
                dialog.stage = Stage::Save {
                    message: tr("已使用 sumi 默认设置").into(),
                };
            }
            Stage::Review(plan) => {
                if let Some(plan) = plan
                    && let Err(error) =
                        plan.check_settings_outputs(&self.ui_cfg_path, &self.tools_path)
                {
                    dialog.error = error;
                    return MigrationOutcome::Open;
                }
                let input = plan
                    .as_ref()
                    .map(|p| p.input)
                    .filter(|i| *i != LegacyInput::default());
                let message = match plan {
                    Some(plan) if has_files_or_bindings(plan) => {
                        match self.apply_migration(plan, dialog.legacy) {
                            Ok(message) => {
                                settings_draft
                                    .sai_assets
                                    .clone_from(&self.ui_cfg.sai_assets);
                                message
                            }
                            Err(error) => {
                                dialog.error = error;
                                return MigrationOutcome::Open;
                            }
                        }
                    }
                    _ => match (dialog.legacy, input.is_some()) {
                        (true, true) => tr("已还原支持的 Ver.1 操作。已继承 Ver.1 输入设置"),
                        (true, false) => tr("已还原支持的 Ver.1 操作"),
                        (false, true) => tr("已继承 Ver.1 输入设置"),
                        (false, false) => "",
                    }
                    .into(),
                };
                if dialog.legacy {
                    self.ui_cfg.restore_ver1_operations();
                    settings_draft.restore_ver1_operations();
                }
                if let Some(input) = input {
                    input.apply_live(&mut self.ui_cfg, &mut self.tablet);
                    input.apply_to(settings_draft);
                    if let Some(on) = input.layer_auto_select {
                        self.tool_gestures.marquee_pick = on;
                        self.tool_gestures.ctrl_pick = on;
                    }
                    if let Some(level) = input.stabilizer {
                        self.stabilizer = level;
                    }
                    if let Some(merged) = input.pick_merged {
                        self.pick_merged = merged;
                    }
                }
                let keys_changed = plan.as_ref().is_some_and(|p| !p.shortcuts.is_empty());
                self.mark_migration_settings(keys_changed);
                dialog.stage = Stage::Save { message };
            }
            Stage::Save { .. } => {}
        }
        let Stage::Save { message } = &dialog.stage else {
            unreachable!()
        };
        let tools = self
            .tools_snapshot()
            .save_if_changed(&mut self.tools_saved, &self.tools_path);
        let result = tools.and(self.retry_migration_settings());
        if let Err(error) = result {
            dialog.error = trf(
                "无法保存 sumi 设置：{error}",
                &[("error", &crate::i18n::error_text(&error))],
            );
            return MigrationOutcome::Open;
        }
        self.status.clone_from(message);
        MigrationOutcome::Close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_retries_only_settings_that_failed_to_save() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("sumi-migration-retry-{}", std::process::id()));
        let keys_path = dir.join("keys.json");
        let ui_path = dir.join("ui.json");
        fs::create_dir_all(&keys_path).unwrap();
        fs::create_dir(&ui_path).unwrap();
        let keys = crate::keymap::Keymap::defaults();
        let mut saved = UiConfig::default();
        let ui = UiConfig {
            min_pressure: 0.4,
            ..Default::default()
        };
        let mut pending = PendingSettings {
            keys: true,
            ui: true,
        };
        assert!(pending.save(&keys, &ui, &mut saved, &ui_path).is_err());
        assert!(pending.keys && pending.ui && saved != ui);
        fs::remove_dir(&ui_path).unwrap();
        assert!(pending.save(&keys, &ui, &mut saved, &ui_path).is_err());
        assert!(pending.keys && !pending.ui && saved == ui);
        fs::remove_file(&ui_path).unwrap();
        fs::remove_dir(&keys_path).unwrap();
        pending.save(&keys, &ui, &mut saved, &ui_path).unwrap();
        assert!(!pending.keys && !pending.ui);
        assert!(keys_path.is_file() && !ui_path.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn inherited_pressure_updates_live_tablet_coordinates() {
        let mut config = UiConfig {
            tablet_mouse_mode: true,
            tablet_mouse_speed: 125,
            ..Default::default()
        };
        let mut tablet = crate::tablet::Tablet::default();
        let input = LegacyInput {
            min_pressure_percent: Some(40),
            ..Default::default()
        };
        input.apply_live(&mut config, &mut tablet);
        let coordinates = tablet.configured_coordinates();
        assert!(coordinates.relative);
        assert_eq!(coordinates.speed, 125);
        assert_eq!(coordinates.min_pressure, 0.4);
        assert_eq!(config.min_pressure, coordinates.min_pressure);
    }
}
