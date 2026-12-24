//! The settings dialog occupies 1200×900 physical pixels. Its contents
//! scale with the interface. A page list sits beside the active page.
//! Changes go into a draft UiConfig. Unsupported options stay greyed out.

use eframe::egui::{self, Id};

use super::App;
use super::migrate::{MigrationDialog, MigrationOutcome};
use crate::ui::config::{ProcessPriority, Rendering, TabletApi, UiConfig};
use crate::ui::dialog::Answer;
use crate::ui::theme as t;
use sumi_core::parallelism::CpuAssignment;

#[path = "file_viewer.rs"]
pub(super) mod file_viewer;
use file_viewer::{Destination, FileViewer};

mod controls;
mod environment;
mod history;
mod keyboard;
mod layout;
mod preferences;
mod tablet_options;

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
    /// Check only on OK. A failed check must keep even unfinished text edits.
    fn validate(&self) -> Result<(), String> {
        if let Some(path) = &self.config.pending_history_directory {
            crate::environment::validate_history_directory(path)?;
        }
        Ok(())
    }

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

// Translate on each draw. Both the ordinal here and the row index within
// each table feed persistent IDs, including the numeric edit buffers.
fn page_items(page: usize) -> Vec<It> {
    match page {
        0 => tablet_options::items(),
        1 => keyboard::items(),
        2 => history::items(),
        3 => environment::items(),
        _ => preferences::items(),
    }
}

impl App {
    pub(crate) fn file_viewer_open(&self) -> bool {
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
        if matches!(destination, Destination::Save { .. }) && self.doc.transform.is_some() {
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
        let data_dir = self.history_root.display().to_string();
        let answer = layout::show(
            ctx,
            &mut d,
            &self.metrics,
            &data_dir,
            self.ui_cfg.tablet_api,
            self.tablet.active(),
        );
        match answer {
            Some(Answer::Ok) => {
                if let Err(error) = d.validate() {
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

/// The configuration flag behind a check box.
fn bool_field(c: &mut UiConfig, key: Key) -> Option<&mut bool> {
    Some(match key {
        Key::TailEraser => &mut c.pen_tail_eraser,
        Key::Spill => &mut c.history_spill,
        Key::KeepHistory => &mut c.keep_history,
        Key::KeepUnsaved => &mut c.keep_unsaved_history,
        Key::Reopen => &mut c.reopen_history,
        Key::SpacePan => &mut c.space_pan,
        Key::AltPick => &mut c.alt_pick,
        Key::SpringTool => &mut c.spring_tool,
        Key::SpringGroup => &mut c.spring_group,
        Key::SpringColor => &mut c.spring_color,
        Key::SpringFunction => &mut c.spring_function,
        Key::SpringDrag => &mut c.spring_drag,
        Key::RepeatTool => &mut c.repeat_tool,
        Key::RepeatGroup => &mut c.repeat_group,
        Key::AltSpaceMenu => &mut c.alt_space_system_menu,
        Key::HiddenAdjustments => &mut c.allow_hidden_layer_adjustments,
        Key::MergeClipping => &mut c.merge_clipping_without_mask,
        Key::LegacyScroll => &mut c.legacy_scroll_range,
        Key::Ver1StrokeTaper => &mut c.ver1_stroke_taper,
        Key::StabilizedCircle => &mut c.stabilized_brush_circle,
        Key::ActualCircle => &mut c.actual_brush_circle,
        Key::RelativeSize => &mut c.relative_brush_size,
        Key::FileViewer => &mut c.use_file_viewer,
        Key::FilesystemPaths => &mut c.filesystem_paths,
        Key::OpenFolder => &mut c.remember_open_folder,
        Key::ExportFolder => &mut c.remember_export_folder,
        Key::CommonNames => &mut c.common_blend_names,
        Key::ExtraBlend => &mut c.extra_blend_modes,
        Key::NoDouble => &mut c.disable_double_click,
        Key::KeepFloating => &mut c.keep_floating_panels,
        Key::ReverseWheel => &mut c.reverse_wheel,
        Key::WheelCenter => &mut c.wheel_center,
        Key::ResetFit => &mut c.reset_view_fit,
        Key::HideNav => &mut c.hide_nav_frame,
        _ => return None,
    })
}

/// A number box: how it reads and writes the configuration, and the range
/// its typed value is clamped to first.
#[derive(Clone, Copy)]
struct NumberSpec {
    get: fn(&UiConfig) -> f64,
    set: fn(&mut UiConfig, f64),
    min: f64,
    max: f64,
}

impl NumberSpec {
    // Inputs can stay invalid while focused. Only finite edits change the
    // draft, and clamping happens before the per-field conversion.
    fn edit(self, config: &mut UiConfig, text: &str) {
        if let Ok(v) = text.trim().trim_end_matches('%').trim().parse::<f64>()
            && v.is_finite()
        {
            (self.set)(config, v.clamp(self.min, self.max));
        }
    }
}

fn number_spec(key: Key) -> Option<NumberSpec> {
    let n = |get, set, min, max| Some(NumberSpec { get, set, min, max });
    match key {
        Key::MinPressure => n(
            |c| c.min_pressure as f64 * 100.0,
            |c, v| c.min_pressure = (v / 100.0) as _,
            0.0,
            50.0,
        ),
        Key::SpringMin => n(
            |c| c.spring_min_ms as f64,
            |c, v| c.spring_min_ms = v as _,
            0.0,
            10000.0,
        ),
        Key::ModifierSuppress => n(
            |c| c.modifier_suppress_ms as f64,
            |c, v| c.modifier_suppress_ms = v as _,
            0.0,
            10000.0,
        ),
        Key::MoveDistance => n(
            |c| c.move_distance.into(),
            |c, v| c.move_distance = v as _,
            0.0,
            100.0,
        ),
        Key::PickDistance => n(
            |c| c.pick_distance.into(),
            |c, v| c.pick_distance = v as _,
            0.0,
            100.0,
        ),
        Key::ZoomDistance => n(
            |c| c.zoom_distance.into(),
            |c, v| c.zoom_distance = v as _,
            0.0,
            100.0,
        ),
        Key::Steps => n(
            |c| c.history_steps as f64,
            |c, v| c.history_steps = v as _,
            1.0,
            100000.0,
        ),
        Key::Budget => n(
            |c| c.history_memory_mb as f64,
            |c, v| c.history_memory_mb = v as _,
            1.0,
            65536.0,
        ),
        Key::Days => n(
            |c| c.history_days as f64,
            |c, v| c.history_days = v as _,
            0.0,
            36500.0,
        ),
        Key::UnsavedDays => n(
            |c| c.unsaved_history_days as f64,
            |c, v| c.unsaved_history_days = v as _,
            0.0,
            36500.0,
        ),
        Key::Margin => n(
            |c| c.fit_margin as f64,
            |c, v| c.fit_margin = v as _,
            0.0,
            1000.0,
        ),
        Key::NavWidth => n(
            |c| c.navigator_max_width as f64,
            |c, v| c.navigator_max_width = v as _,
            512.0,
            4096.0,
        ),
        Key::NavHeight => n(
            |c| c.navigator_max_height as f64,
            |c, v| c.navigator_max_height = v as _,
            512.0,
            4096.0,
        ),
        _ => None,
    }
}

#[cfg(test)]
mod key_tests {
    use super::It::*;
    use super::*;

    #[test]
    fn a_relative_directory_is_invalid_but_leaving_it_unset_is_allowed() {
        let mut dialog = SettingsDialog::new(&UiConfig::default());
        assert!(dialog.validate().is_ok());
        dialog.config.pending_history_directory = Some("relative".into());
        assert!(dialog.validate().is_err());
    }

    #[test]
    fn edits_accept_percent_and_clamp_before_conversion() {
        let mut config = UiConfig::default();
        let pressure = number_spec(Key::MinPressure).unwrap();
        pressure.edit(&mut config, " 25 % ");
        assert_eq!(config.min_pressure, 0.25);
        for text in ["", "-", "NaN", "inf", "-inf", "1e500"] {
            pressure.edit(&mut config, text);
            assert_eq!(config.min_pressure, 0.25);
        }
        pressure.edit(&mut config, "70");
        assert_eq!(config.min_pressure, 0.5);
        pressure.edit(&mut config, "-5");
        assert_eq!(config.min_pressure, 0.0);
    }

    /// Every check box and number box with a key is wired to the
    /// configuration (an unwired one would show greyed out or 0).
    #[test]
    fn every_keyed_control_reads_and_writes_the_config() {
        let mut c = UiConfig::default();
        for page in 0..5 {
            for item in page_items(page) {
                match item {
                    Cb(label, _, Some(key)) => {
                        assert!(bool_field(&mut c, key).is_some(), "check box {label}");
                    }
                    N(label, _, _, Some(key)) => {
                        let n = number_spec(key).unwrap_or_else(|| panic!("number box {label}"));
                        (n.set)(&mut c, n.max);
                        assert_eq!((n.get)(&c), n.max, "{label}");
                    }
                    _ => {}
                }
            }
        }
    }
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
