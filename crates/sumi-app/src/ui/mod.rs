//! sumi's interface, laid out in the SAI 2 style: controls drawn by hand in
//! physical pixels.

pub mod color;
pub mod config;
pub mod dialog;
pub mod dwm;
pub mod icons;
pub mod menu;
pub mod paint;
pub mod pen;
pub mod sysinfo;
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
    let faces = match lang {
        Lang::Ja => vec![("yugothic-ui", "YuGothM.ttc", 1), yahei, malgun],
        // Traditional characters in Taiwan's glyph forms
        Lang::ZhTw => vec![("jhenghei-ui", "msjh.ttc", 1), yahei, malgun],
        Lang::Ko => vec![malgun, yahei],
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
    ctx.set_fonts(defs);
    if let Ok(mut faces) = LOADED_FACES.lock() {
        *faces = loaded;
    }
}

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
