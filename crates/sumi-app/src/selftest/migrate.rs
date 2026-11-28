use super::*;
use crate::ui::config::UiConfig;
use std::fs;

const PREVIEW_SSD: &[u8] =
    include_bytes!("../../../sumi-format/tests/fixtures/preview-settings2.ssd");

#[derive(Debug, PartialEq)]
struct SavedFiles {
    config: Option<Vec<u8>>,
    tools: Option<Vec<u8>>,
    keys: Option<Vec<u8>>,
    material: Option<Vec<u8>>,
}

impl SavedFiles {
    fn snapshot() -> Self {
        let config = UiConfig::path();
        Self {
            config: fs::read(&config).ok(),
            tools: fs::read(config.with_file_name("tools.json")).ok(),
            keys: fs::read(config.with_file_name("keys.json")).ok(),
            material: fs::read(
                config
                    .with_file_name("assets")
                    .join("brushtex/迁移细纹.bmp"),
            )
            .ok(),
        }
    }
}

static BEFORE_PREVIEW: Mutex<Option<SavedFiles>> = Mutex::new(None);

fn source() -> PathBuf {
    UiConfig::path()
        .with_file_name("fixture-SAIv2")
        .join("settings")
}

fn select_fixture(s: &mut Vec<Step>) {
    s.push(Step::Do(App::open_settings));
    s.push(Step::Wait);
    s.push(Step::UiClick("sumi-open-migration"));
    s.extend([Step::Wait, Step::Wait]);
    s.push(Step::UiClick("migrate-ver2"));
    s.push(Step::Wait);
    s.push(Step::UiClick("migrate-legacy"));
    s.push(Step::UiClick("migrate-source"));
    s.push(Step::Keys(vec![(Key::A, Modifiers::COMMAND)]));
    s.push(Step::Events(vec![Event::Text(
        source().display().to_string(),
    )]));
    s.push(Step::DialogButton("sumi-migration", 0));
    s.extend([Step::Wait, Step::Wait]);
}

pub(super) fn first_run(s: &mut Vec<Step>) {
    // the self-test never looks for an older SAI (see `sai_found`), so its
    // first launch asks nothing and saves the defaults at startup
    s.push(Step::Do(|app| {
        check(
            "first launch without SAI asks nothing and saves the defaults",
            app.settings.is_none() && UiConfig::path().is_file() && app.status.is_empty(),
            format!("ui.json, status {:?}", app.status),
        );
    }));
    s.push(Step::Do(|app| {
        let root = source();
        let tools = root.join("custool/nrm");
        fs::create_dir_all(&tools).unwrap();
        fs::write(root.join("settings2.ssd"), PREVIEW_SSD).unwrap();
        fs::write(
            tools.join("_1.saitgrp"),
            "name=U:迁移样本组\n.\n0=1\n--EOF--\n",
        )
        .unwrap();
        fs::write(
            tools.join("1.saitdat"),
            "tidstr=S:pencil\nname=U:迁移铅笔\ncursize=I:270\n--EOF--\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("brushtex")).unwrap();
        let texture = sumi_core::texture::Texture {
            width: 256,
            height: 256,
            gray: vec![123; 256 * 256],
        };
        fs::write(root.join("brushtex/迁移细纹.bmp"), texture.to_bmp()).unwrap();
        stash("migration tool count", app.custom_tools.len() as f32);
        stash("migration group count", app.extra_sets.len() as f32);
        *BEFORE_PREVIEW.lock().unwrap() = Some(SavedFiles::snapshot());
    }));
    select_fixture(s);
    s.push(Step::Do(|app| {
        check(
            "preview leaves tools unchanged",
            app.custom_tools.len() == stashed("migration tool count") as usize,
            "before confirmation",
        );
        check(
            "preview writes no settings or textures",
            BEFORE_PREVIEW.lock().unwrap().as_ref() == Some(&SavedFiles::snapshot()),
            "sumi profile",
        );
    }));
    s.push(Step::DialogButton("sumi-migration", 2));
    s.push(Step::Do(|app| {
        check(
            "cancel returns to settings",
            app.settings.as_ref().is_some_and(|d| d.migration.is_none()),
            "manual entry",
        );
        check(
            "cancel leaves tool groups unchanged",
            app.extra_sets.len() == stashed("migration group count") as usize,
            "fixture",
        );
        check(
            "cancel writes no settings or textures",
            BEFORE_PREVIEW.lock().unwrap().take() == Some(SavedFiles::snapshot()),
            "sumi profile",
        );
    }));
    s.push(Step::DialogButton("sumi-settings", 1));
}

pub(super) fn confirm_import(s: &mut Vec<Step>) {
    s.push(Step::Do(|app| {
        stash("migration final tool count", app.custom_tools.len() as f32)
    }));
    select_fixture(s);
    s.push(Step::DialogButton("sumi-migration", 1));
    s.push(Step::Do(|app| {
        let saved = UiConfig::load(&UiConfig::path());
        check(
            "confirmed Ver.1 operations persist",
            saved.spring_tool
                && saved.reverse_wheel
                && saved.legacy_scroll_range
                && saved.spring_min_ms == 250
                && saved.modifier_suppress_ms == 300,
            "ui.json",
        );
        check(
            "confirmation adds fixture pencil",
            app.custom_tools.len() == stashed("migration final tool count") as usize + 2
                && app
                    .custom_tools
                    .iter()
                    .rev()
                    .take(2)
                    .any(|t| t.name == "迁移铅笔" && (t.params.size - 27.0).abs() < 0.01),
            "27 px",
        );
        let chord = crate::keymap::Chord::from_vk(0x7b, 7).unwrap();
        let saved_keys = crate::keymap::Keymap::load(&crate::keymap::Keymap::path());
        check(
            "confirmation imports SSD pencil and persists global shortcut",
            app.custom_tools
                .last()
                .is_some_and(|t| t.name == "墨铅笔" && (t.params.size - 41.0).abs() < 0.01)
                && saved_keys.lookup(&chord) == Some("File_New"),
            "41 px, Ctrl+Shift+Alt+F12",
        );
        check(
            "migration preserves source SSD bytes",
            fs::read(source().join("settings2.ssd")).is_ok_and(|bytes| bytes == PREVIEW_SSD),
            "after confirmation",
        );
        check(
            "confirmed texture appears in picker",
            app.assets.brushtex.iter().any(|name| name == "迁移细纹"),
            "brushtex",
        );
    }));
    s.push(Step::DialogButton("sumi-settings", 1));
}
