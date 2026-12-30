//! sumi's interface, laid out in the SAI 2 style: controls drawn by hand in
//! physical pixels.

pub mod color;
pub mod config;
pub mod dialog;
pub mod dwm;
pub mod file_dialog;
pub mod icons;
pub mod menu;
pub mod paint;
pub mod pen;
pub mod sysinfo;
#[cfg(not(windows))]
mod system_fonts;
pub mod theme;
pub mod widgets;

use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

/// SAI's interface font is Microsoft YaHei UI (judged from its glyphs); use
/// the system's copy (face 1 of msyh.ttc) ahead of egui's fonts. Japanese
/// puts Yu Gothic UI (face 1 of YuGothM.ttc) first, so kanji get Japanese
/// glyph forms, Korean Malgun Gothic. The fonts are Windows' own, read from
/// its Fonts folder and never shipped with sumi (the user chose that over
/// bundling Noto, 2026-11-25, to keep the download small). Missing fonts
/// fall back to egui's own fonts.
#[cfg(windows)]
pub fn install_fonts(ctx: &egui::Context, lang: crate::i18n::Lang) {
    use crate::i18n::Lang;
    let mut defs = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| r"C:\Windows".into())
        .join("Fonts");
    // YaHei UI also covers Latin, Cyrillic and the European accents;
    // Malgun Gothic comes last everywhere for Hangul (layer names typed in
    // Korean), first in Korean
    let yahei = ("yahei-ui", "msyh.ttc", 1);
    let malgun = ("malgun-gothic", "malgun.ttf", 0);
    let segoe = ("segoe-ui", "segoeui.ttf", 0);
    let faces = match lang {
        Lang::Ja => vec![("yugothic-ui", "YuGothM.ttc", 1), yahei, malgun],
        // Traditional characters in Taiwan's glyph forms
        Lang::ZhTw => vec![("jhenghei-ui", "msjh.ttc", 1), yahei, malgun],
        Lang::Ko => vec![malgun, yahei],
        // YaHei UI lacks most Vietnamese letters; a word must not mix fonts
        Lang::Vi => vec![segoe, yahei, malgun],
        _ => vec![yahei, malgun],
    };
    let mut at = 0;
    let mut loaded = Vec::new();
    for (name, file, index) in faces {
        let Ok(bytes) = std::fs::read(dir.join(file)) else {
            continue;
        };
        loaded.push(name);
        let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes);
        defs.font_data
            .insert(name.into(), Arc::new(FontData::from_blob(data, index)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            defs.families
                .entry(family)
                .or_default()
                .insert(at, name.into());
        }
        at += 1;
    }
    // Names of layers and files can be in any language. After every other
    // font, so they only supply characters nothing above has: Vietnamese,
    // Greek, Hebrew and Arabic letters (egui does not join or reorder the
    // last two), and Thai.
    for (name, file) in LAST_FACES {
        if defs.font_data.contains_key(name) {
            continue; // already in front
        }
        let Ok(bytes) = std::fs::read(dir.join(file)) else {
            continue;
        };
        defs.font_data
            .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            defs.families.entry(family).or_default().push(name.into());
        }
    }
    ctx.set_fonts(defs);
    if let Ok(mut faces) = LOADED_FACES.lock() {
        *faces = loaded;
    }
}

/// The desktop's sans-serif fonts ahead of egui's (see [`system_fonts`]).
/// eframe finds a system font for characters none of these has.
#[cfg(not(windows))]
pub fn install_fonts(ctx: &egui::Context, lang: crate::i18n::Lang) {
    const NAMES: [&str; 3] = ["system-1", "system-2", "system-3"];
    // sumi centres its text on the line's middle, in boxes measured for
    // YaHei UI. Other fonts have more room above: Noto Sans CJK sat a pixel
    // lower and touched the sliders.
    const YAHEI_BASELINE: f32 = 0.381;
    let mut defs = FontDefinitions::default();
    let mut loaded = Vec::new();
    for (name, face) in NAMES.into_iter().zip(system_fonts::faces(lang)) {
        let Ok(bytes) = std::fs::read(&face.path) else {
            continue;
        };
        let baseline = sumi_core::text::baseline_below_middle(&bytes, face.index);
        let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes);
        let mut data = FontData::from_blob(blob, face.index);
        data.tweak.y_offset_factor = YAHEI_BASELINE - baseline.unwrap_or(YAHEI_BASELINE);
        if face.variable {
            data.tweak.coords.push(b"wght", 400.0);
        }
        defs.font_data.insert(name.into(), Arc::new(data));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            defs.families
                .entry(family)
                .or_default()
                .insert(loaded.len(), name.into());
        }
        loaded.push(name);
    }
    ctx.set_fonts(defs);
    if let Ok(mut faces) = LOADED_FACES.lock() {
        *faces = loaded;
    }
}

/// The system fonts at the very end of the list ([`install_fonts`]).
#[cfg(windows)]
const LAST_FACES: [(&str, &str); 2] = [
    ("segoe-ui", "segoeui.ttf"),
    ("leelawadee-ui", "LeelawUI.ttf"),
];

static LOADED_FACES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// The system font faces the last [`install_fonts`] put in front, first
/// first (for the self-test).
pub fn loaded_faces() -> Vec<&'static str> {
    LOADED_FACES.lock().map(|f| f.clone()).unwrap_or_default()
}

/// Installs the interface language's fonts when the language changed since
/// the last call (or on the first call).
pub fn ensure_fonts(ctx: &egui::Context) {
    use std::sync::Mutex;
    static INSTALLED: Mutex<Option<crate::i18n::Lang>> = Mutex::new(None);
    let lang = crate::i18n::lang();
    let Ok(mut installed) = INSTALLED.lock() else {
        return;
    };
    if *installed != Some(lang) {
        install_fonts(ctx, lang);
        *installed = Some(lang);
    }
}

#[cfg(test)]
mod font_tests {
    #[cfg(windows)]
    use super::*;

    /// Letters YaHei UI and Malgun Gothic lack still have a glyph.
    #[cfg(windows)]
    #[test]
    fn names_in_other_languages_have_glyphs() {
        let fonts = std::path::Path::new(r"C:\Windows\Fonts");
        if LAST_FACES.iter().any(|(_, f)| !fonts.join(f).exists()) {
            return; // not Windows, or a Windows without these fonts
        }
        let ctx = egui::Context::default();
        install_fonts(&ctx, crate::i18n::Lang::Zh);
        let _ = ctx.run_ui(Default::default(), |ui| {
            let id = egui::FontId::proportional(12.0);
            for text in ["Lớp vẽ", "ชั้นภาพ", "שכבה", "طبقة", "图层", "레이어", "Ebene"]
            {
                let ok = ui.ctx().fonts_mut(|f| f.has_glyphs(&id, text));
                assert!(ok, "{text}");
            }
        });
    }
}
