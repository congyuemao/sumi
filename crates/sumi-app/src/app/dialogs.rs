//! The dialogs that sumi already had, laid out like SAI 2's (sizes and
//! positions from spec-dialogs.md, 100 %): 新建画布 448×282, 图像大小
//! 418×423, 画布大小 421×420, 扩展选区 / 收缩选区 346×142 / 164, 图层属性
//! 299×108.
//! Preset management adapted from GrazySAI's paint-app/src/main.rs
//! (MIT, 0dece6ff075471c662c1aaf62d67ff750df37fc9; see THIRD-PARTY-NOTICES.md).

mod export;
mod layer_selection;
mod new_canvas;
mod resize;
mod tool;

use eframe::egui;
use sumi_core::resample::Mode;
use sumi_core::{Anchor, Document};

use super::{
    App, CanvasSizeDialog, GrowDialog, ImageSizeDialog, NewDocDialog, PrintFields, pen, tool_key,
    tool_panel, tools_store,
};
use crate::i18n::tr;
use crate::ui::config::CanvasPreset;
use crate::ui::widgets::DropItem;

/// sumi's resampling modes with SAI's names.
pub fn mode_label(m: Mode) -> &'static str {
    match m {
        Mode::Nearest => tr("最近邻"),
        Mode::Bilinear => tr("两次线性"),
        Mode::Bicubic => tr("两次立方"),
        Mode::Lanczos2 => "Lanczos 2",
        Mode::Lanczos3 => "Lanczos 3",
    }
}

/// A tool's name as SAI keeps it: 8 half-width characters, or 4
/// full-width ones (the hint in its properties dialog). ASCII and
/// half-width kana, Hangul and symbols count one, everything else two.
pub(crate) fn fit_tool_name(name: &str) -> String {
    let mut room = 8u32;
    name.chars()
        .take_while(|&c| {
            let w = match c {
                '\0'..='\x7f' | '\u{ff61}'..='\u{ffdc}' | '\u{ffe8}'..='\u{ffee}' => 1,
                _ => 2,
            };
            let fits = w <= room;
            room = room.saturating_sub(w);
            fits
        })
        .collect()
}

/// dpi of a document (`.sai2` stores dots per centimetre × 65536).
pub fn doc_dpi(doc: &Document) -> f64 {
    f64::from(doc.resolution) / 65536.0 * 2.54
}

fn items(list: &[&str]) -> Vec<DropItem> {
    list.iter().map(|s| DropItem::Text((*s).into())).collect()
}

impl App {
    pub fn dialogs(&mut self, ctx: &egui::Context) {
        self.color_dialog(ctx);
        if self.assets.generation != sumi_core::texture::generation() {
            self.assets = super::assets::AssetLists::scan();
            self.clear_document_tiles();
        }
        if self.asset_creation.is_some() {
            self.asset_creation_dialog(ctx);
        } else {
            self.asset_manager_dialog(ctx);
        }
        self.new_doc_dialog(ctx);
        self.image_size_dialog(ctx);
        self.canvas_size_dialog(ctx);
        self.grow_dialog(ctx);
        self.layer_props_dialog(ctx);
        self.tool_props_dialog(ctx);
        self.confirm_tool_record(ctx);
        self.settings_dialog(ctx);
        self.about_dialog(ctx);
        self.filter_dialog(ctx);
        self.jpeg_dialog(ctx);
        self.bitmap_dialog(ctx);
        self.keys_dialog(ctx);
        self.tool_tab_dialog(ctx);
        self.tool_tab_menu(ctx);
        self.view_tab_menu(ctx);
    }
}

// keep the old structs' constructors in one place
impl NewDocDialog {
    fn apply_preset(&mut self, index: usize, p: &CanvasPreset) {
        self.preset = Some(index);
        self.width = p.width;
        self.height = p.height;
        self.dpi = p.dpi;
    }

    pub fn from_doc(doc: &Document, name: String) -> Self {
        NewDocDialog {
            name,
            width: doc.width,
            height: doc.height,
            transparent: doc.background.is_none(),
            dpi: doc_dpi(doc),
            unit: 0,
            dpi_unit: 0,
            preset: None,
            preset_editor: None,
        }
    }
}

impl CanvasSizeDialog {
    pub fn for_doc(doc: &Document) -> Self {
        CanvasSizeDialog {
            width: doc.width,
            height: doc.height,
            anchor: Anchor::Center,
            extension: false,
            edges: [0; 4],
            edge_text: std::array::from_fn(|_| "0".into()),
            edge_unit: 0,
            print: PrintFields::for_doc(doc),
        }
    }
}

impl ImageSizeDialog {
    pub fn for_doc(doc: &Document) -> Self {
        ImageSizeDialog {
            width: doc.width,
            height: doc.height,
            keep_ratio: true,
            mode: Mode::Bicubic,
            print: PrintFields::for_doc(doc),
            lock_pixels: false,
            dpi_base: (doc.width, doc.height, doc_dpi(doc)),
        }
    }
}

impl GrowDialog {
    pub fn new(grow: bool) -> Self {
        GrowDialog {
            pixels: 4,
            grow,
            feather: false,
        }
    }

    pub fn feather() -> Self {
        GrowDialog {
            pixels: 8,
            grow: true,
            feather: true,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tool_names_fit_eight_half_width_or_four_full_width() {
        use super::fit_tool_name as fit;
        assert_eq!(fit("pencil"), "pencil");
        assert_eq!(fit("airbrush2"), "airbrush");
        assert_eq!(fit("水彩笔刷测试"), "水彩笔刷"); // i18n: keep
        assert_eq!(fit("ab水彩笔刷"), "ab水彩笔"); // i18n: keep
        // a full-width character that does not fit is left out whole
        assert_eq!(fit("abcdefg水"), "abcdefg"); // i18n: keep
        assert_eq!(fit("ｱｲｳｴｵｶｷｸｹ"), "ｱｲｳｴｵｶｷｸ"); // i18n: keep
    }

    #[test]
    fn eight_halfwidth_arrows_fit_the_tool_name() {
        let name = "\u{ffe9}".repeat(8);
        assert_eq!(super::fit_tool_name(&name), name);
    }

    #[test]
    fn halfwidth_hangul_and_symbols_use_one_name_slot_at_the_boundaries() {
        for c in ['\u{ff61}', '\u{ffa1}', '\u{ffdc}', '\u{ffe8}', '\u{ffee}'] {
            assert_eq!(
                super::fit_tool_name(&format!("1234567{c}x")),
                format!("1234567{c}")
            );
        }
        for c in ['\u{ff60}', '\u{ffdd}', '\u{ffe7}', '\u{ffef}'] {
            assert_eq!(super::fit_tool_name(&format!("1234567{c}")), "1234567");
        }
    }
}
