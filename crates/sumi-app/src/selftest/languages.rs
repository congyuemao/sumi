//! Interface languages: in every language besides Chinese, each menu-bar
//! menu opens by its Alt mnemonic, the interface font fits the language,
//! and nothing shown is missing from the complete languages' files.
//! Screenshots `menu-<code>-<n>.png` (n = menu 0..9).

use std::sync::atomic::AtomicUsize;

use super::*;
use crate::i18n::{self, Lang};

/// The menu-bar titles, in menu order. Each language puts its own
/// mnemonic letter in them (German `&Datei` opens with Alt+D).
const MENUS: [&str; 10] = [
    "文件(&F)",
    "编辑(&E)",
    "图像(&C)",
    "图层(&L)",
    "选择(&S)",
    "尺子(&R)",
    "滤镜(&T)",
    "视图(&V)",
    "窗口(&W)",
    "其他(&O)",
];

/// The key that opens the menu `title` in `lang`.
fn mnemonic_key(lang: Lang, title: &'static str) -> Key {
    let shown = i18n::tr_in(lang, title);
    crate::ui::paint::split_mnemonic(shown)
        .1
        .and_then(|(_, c)| Key::from_name(&c.to_string()))
        .unwrap_or_else(|| panic!("no mnemonic key in {shown:?}"))
}

/// Which of `Lang::ALL` the steps are on.
static CURRENT: AtomicUsize = AtomicUsize::new(0);

fn current() -> Lang {
    Lang::ALL[CURRENT.load(Ordering::Relaxed)]
}

pub(super) fn languages(s: &mut Vec<Step>) {
    s.push(Step::Do(|_| {
        // whatever earlier steps looked up in Chinese doesn't count
        i18n::take_missing();
    }));
    for (index, lang) in Lang::ALL.into_iter().enumerate() {
        if lang == Lang::Zh {
            continue;
        }
        // Step::Do takes plain functions: the language goes through CURRENT
        s.push(Step::Do(match index {
            1 => |_| switch(1),
            2 => |_| switch(2),
            3 => |_| switch(3),
            4 => |_| switch(4),
            5 => |_| switch(5),
            6 => |_| switch(6),
            7 => |_| switch(7),
            8 => |_| switch(8),
            9 => |_| switch(9),
            10 => |_| switch(10),
            11 => |_| switch(11),
            _ => |_| switch(12),
        }));
        s.extend((0..3).map(|_| Step::Wait));
        for (n, title) in MENUS.into_iter().enumerate() {
            s.push(Step::OpenMenu(mnemonic_key(lang, title)));
            s.push(Step::Hold(Modifiers::NONE));
            // past the pop-up's fade-in, for a clean screenshot
            s.extend((0..8).map(|_| Step::Wait));
            s.push(Step::FrameCheck(|app, _| {
                check(
                    "menu opens by its mnemonic in another language",
                    app.menu.is_open(),
                    format!("{:?}", i18n::lang()),
                );
            }));
            let shot: &'static str = Box::leak(format!("menu-{}-{n}.png", lang.code()).into());
            s.push(Step::Screenshot(shot));
            s.push(Step::Wait);
            keys(s, Key::Escape, Modifiers::NONE);
            s.push(Step::Wait);
        }
        s.push(Step::FrameCheck(|_, _| {
            let lang = current();
            check(
                "interface language switched",
                i18n::lang() == lang,
                format!("{:?} / {lang:?}", i18n::lang()),
            );
            let faces = crate::ui::loaded_faces();
            let first = faces.first().copied().unwrap_or("egui");
            let (wanted, file) = match lang {
                Lang::Ja => ("yugothic-ui", "YuGothM.ttc"),
                Lang::Ko => ("malgun-gothic", "malgun.ttf"),
                Lang::ZhTw => ("jhenghei-ui", "msjh.ttc"),
                Lang::Vi => ("segoe-ui", "segoeui.ttf"),
                _ => ("yahei-ui", "msyh.ttc"),
            };
            check(
                "interface font follows the language",
                first == wanted || !font_installed(file),
                format!("{lang:?}: {faces:?}"),
            );
            let missing = i18n::take_missing();
            if i18n::COMPLETE.contains(&lang) {
                check(
                    "every menu text has a translation",
                    missing.is_empty(),
                    format!("{lang:?}: {missing:?}"),
                );
            } else {
                eprintln!(
                    "selftest: note {}: {} menu texts not translated yet (shown in English)",
                    lang.code(),
                    missing.len()
                );
            }
        }));
    }
    s.push(Step::Do(|app| {
        // default names follow the language
        i18n::set_lang(Lang::En);
        app.new_document(16, 16, false);
        let en = app.doc.editor.document().layers[0].props.name.clone();
        app.run_pending(crate::app::Pending::CloseDoc);
        i18n::set_lang(Lang::Zh);
        app.new_document(16, 16, false);
        let zh = app.doc.editor.document().layers[0].props.name.clone();
        app.run_pending(crate::app::Pending::CloseDoc);
        check(
            "new layers are named in the interface language",
            en == "Layer1" && zh == "图层1",
            format!("{en} / {zh}"),
        );
    }));
    s.extend((0..3).map(|_| Step::Wait));
}

fn switch(index: usize) {
    CURRENT.store(index, Ordering::Relaxed);
    i18n::set_lang(Lang::ALL[index]);
}

fn font_installed(file: &str) -> bool {
    std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| r"C:\Windows".into())
        .join("Fonts")
        .join(file)
        .is_file()
}
