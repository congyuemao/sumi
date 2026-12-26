//! Default names for things the program creates (layers, folders, rulers),
//! in the interface language.
//!
//! The language is process-wide: sumi.exe sets it from its language setting
//! and the MCP server from the same setting in `ui.json`. A name is chosen
//! when the thing is created and is stored like any other name, so changing
//! the language later does not rename anything. Replaying a journal under a
//! different language gives the default names of that language.
//!
//! Layer and folder names in languages other than Chinese and Japanese are
//! GrazySAI's (MIT); the rest are sumi's own.

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

/// An interface language: GrazySAI's set of languages plus Traditional
/// Chinese (Taiwan), Indonesian and Vietnamese.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Zh,
    /// Traditional Chinese as used in Taiwan.
    #[serde(rename = "zh-tw")]
    ZhTw,
    En,
    Ja,
    Ko,
    Ru,
    Uk,
    De,
    Fr,
    Es,
    /// Brazilian Portuguese.
    Pt,
    /// Indonesian.
    Id,
    /// Vietnamese.
    Vi,
}

impl Lang {
    /// In the order of the language list.
    pub const ALL: [Lang; 13] = [
        Lang::Zh,
        Lang::ZhTw,
        Lang::En,
        Lang::Ja,
        Lang::Ko,
        Lang::Ru,
        Lang::Uk,
        Lang::De,
        Lang::Fr,
        Lang::Es,
        Lang::Pt,
        Lang::Id,
        Lang::Vi,
    ];

    /// The language for a BCP 47 tag such as `zh-CN`, `pt-BR` or `en-US`,
    /// by its primary subtag; languages sumi lacks are English. For Chinese,
    /// an explicit script takes precedence over the regional default.
    pub fn from_tag(tag: &str) -> Lang {
        let mut parts = tag.split(['-', '_']).map(|p| p.to_ascii_lowercase());
        let primary = parts.next().unwrap_or_default();
        if primary == "zh" {
            let mut regional = Lang::Zh;
            for part in parts.take_while(|p| p.len() > 1) {
                match part.as_str() {
                    "hans" => return Lang::Zh,
                    "hant" => return Lang::ZhTw,
                    "tw" | "hk" | "mo" => regional = Lang::ZhTw,
                    _ => {}
                }
            }
            return regional;
        }
        Lang::ALL
            .into_iter()
            .find(|l| l.code() == primary)
            .unwrap_or(Lang::En)
    }

    /// The system's interface language (English when it can't be read).
    pub fn system() -> Lang {
        sys_locale::get_locale().map_or(Lang::En, |tag| Lang::from_tag(&tag))
    }

    /// The code in `ui.json` and the translation file names: ISO 639-1,
    /// and `zh-tw` for Traditional Chinese.
    pub fn code(self) -> &'static str {
        match self {
            Lang::Zh => "zh",
            Lang::ZhTw => "zh-tw",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::Ru => "ru",
            Lang::Uk => "uk",
            Lang::De => "de",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Pt => "pt",
            Lang::Id => "id",
            Lang::Vi => "vi",
        }
    }

    /// The language's own name, as shown in the language list.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Zh => "简体中文",
            Lang::ZhTw => "繁體中文（台灣）",
            Lang::En => "English",
            Lang::Ja => "日本語",
            Lang::Ko => "한국어",
            Lang::Ru => "Русский",
            Lang::Uk => "Українська",
            Lang::De => "Deutsch",
            Lang::Fr => "Français",
            Lang::Es => "Español",
            Lang::Pt => "Português (Brasil)",
            Lang::Id => "Bahasa Indonesia",
            Lang::Vi => "Tiếng Việt",
        }
    }

    fn index(self) -> u8 {
        Lang::ALL.iter().position(|&l| l == self).unwrap_or(0) as u8
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

/// Sets the language for default names.
pub fn set_lang(lang: Lang) {
    LANG.store(lang.index(), Ordering::Relaxed);
}

/// The language for default names.
pub fn lang() -> Lang {
    Lang::ALL
        .get(LANG.load(Ordering::Relaxed) as usize)
        .copied()
        .unwrap_or_default()
}

/// One name per language, in `Lang::ALL` order.
type Names = [&'static str; 13];

fn pick(names: &Names) -> &'static str {
    names[lang().index() as usize]
}

/// A new raster layer ("图层1", "Layer1").
pub fn layer(n: impl std::fmt::Display) -> String {
    const NAMES: Names = [
        "图层",
        "圖層",
        "Layer",
        "レイヤー",
        "레이어",
        "Слой",
        "Шар",
        "Ebene",
        "Calque",
        "Capa",
        "Camada",
        "Layer",
        "Lớp ",
    ];
    format!("{}{n}", pick(&NAMES))
}

/// A new folder.
pub fn folder(n: impl std::fmt::Display) -> String {
    const NAMES: Names = [
        "图层组",
        "圖層資料夾",
        "Folder",
        "フォルダー",
        "폴더",
        "Папка",
        "Тека",
        "Ordner",
        "Dossier",
        "Carpeta",
        "Pasta",
        "Folder",
        "Nhóm ",
    ];
    format!("{}{n}", pick(&NAMES))
}

/// A new pen (linework) layer.
pub fn pen_layer(n: impl std::fmt::Display) -> String {
    const NAMES: Names = [
        "钢笔",
        "鋼筆",
        "Pen",
        "ペン",
        "펜",
        "Перо",
        "Перо",
        "Stift",
        "Plume",
        "Pluma",
        "Caneta",
        "Pena",
        "Bút nét ",
    ];
    format!("{}{n}", pick(&NAMES))
}

/// A new shape layer.
pub fn shape_layer(n: impl std::fmt::Display) -> String {
    const NAMES: Names = [
        "形状",
        "形狀",
        "Shape",
        "図形",
        "도형",
        "Фигура",
        "Фігура",
        "Form",
        "Forme",
        "Forma",
        "Forma",
        "Bentuk",
        "Hình ",
    ];
    format!("{}{n}", pick(&NAMES))
}

/// A new text layer.
pub fn text_layer(n: impl std::fmt::Display) -> String {
    const NAMES: Names = [
        "文字",
        "文字",
        "Text",
        "テキスト",
        "텍스트",
        "Текст",
        "Текст",
        "Text",
        "Texte",
        "Texto",
        "Texto",
        "Teks",
        "Chữ ",
    ];
    format!("{}{n}", pick(&NAMES))
}

/// The background layer of an exported Photoshop file.
pub fn background() -> String {
    const NAMES: Names = [
        "背景",
        "背景",
        "Background",
        "背景",
        "배경",
        "Фон",
        "Тло",
        "Hintergrund",
        "Arrière-plan",
        "Fondo",
        "Plano de fundo",
        "Latar Belakang",
        "Nền",
    ];
    pick(&NAMES).into()
}

/// Imported Ver.1 tool groups use 0 for normal layers, 1 for linework
/// layers and 2 for shape layers.
pub fn ver1_tools(kind: usize) -> String {
    const NAMES: [Names; 3] = [
        [
            "普通工具",
            "一般工具",
            "Normal Layer Tools",
            "通常レイヤーツール",
            "일반 레이어 도구",
            "Инструменты слоя",
            "Інструменти шару",
            "Ebenenwerkzeuge",
            "Outils de calque",
            "Herramientas de capa",
            "Ferramentas de camada",
            "Alat Layer Biasa",
            "Công cụ lớp thường",
        ],
        [
            "钢笔工具",
            "鋼筆工具",
            "Linework Layer Tools",
            "ペン入れレイヤーツール",
            "펜 레이어 도구",
            "Инструменты векторного слоя",
            "Інструменти векторного шару",
            "Linienebenen-Werkzeuge",
            "Outils de calque de tracé",
            "Herramientas de capa de trazos",
            "Ferramentas de camada de traços",
            "Alat Layer Pena",
            "Công cụ lớp bút nét",
        ],
        [
            "形状工具",
            "形狀工具",
            "Shape Layer Tools",
            "図形レイヤーツール",
            "도형 레이어 도구",
            "Инструменты слоя фигур",
            "Інструменти шару фігур",
            "Formebenen-Werkzeuge",
            "Outils de calque de formes",
            "Herramientas de capa de formas",
            "Ferramentas de camada de formas",
            "Alat Layer Bentuk",
            "Công cụ lớp hình",
        ],
    ];
    pick(&NAMES[kind.min(2)]).into()
}

/// A new perspective grid layer.
pub fn perspective_grid() -> String {
    const NAMES: Names = [
        "透视网格",
        "透視網格",
        "Perspective Grid",
        "透視グリッド",
        "투시 격자",
        "Сетка перспективы",
        "Сітка перспективи",
        "Perspektivraster",
        "Grille de perspective",
        "Cuadrícula de perspectiva",
        "Grade de perspectiva",
        "Grid Perspektif",
        "Lưới phối cảnh",
    ];
    pick(&NAMES).into()
}

/// A new symmetry ruler layer.
pub fn symmetry_ruler() -> String {
    const NAMES: Names = [
        "对称尺",
        "對稱尺規",
        "Symmetric Ruler",
        "対称定規",
        "대칭 자",
        "Линейка симметрии",
        "Лінійка симетрії",
        "Symmetrielineal",
        "Règle de symétrie",
        "Regla de simetría",
        "Régua de simetria",
        "Penggaris Simetri",
        "Thước đối xứng",
    ];
    pick(&NAMES).into()
}

/// A new perspective ruler layer.
pub fn perspective_ruler() -> String {
    const NAMES: Names = [
        "透视尺",
        "透視尺規",
        "Perspective Ruler",
        "透視定規",
        "투시 자",
        "Линейка перспективы",
        "Лінійка перспективи",
        "Perspektivlineal",
        "Règle de perspective",
        "Regla de perspectiva",
        "Régua de perspectiva",
        "Penggaris Perspektif",
        "Thước phối cảnh",
    ];
    pick(&NAMES).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_map_to_languages() {
        assert_eq!(Lang::from_tag("zh-CN"), Lang::Zh);
        assert_eq!(Lang::from_tag("zh_Hant_TW"), Lang::ZhTw);
        assert_eq!(Lang::from_tag("zh-TW"), Lang::ZhTw);
        assert_eq!(Lang::from_tag("zh-HK"), Lang::ZhTw);
        assert_eq!(Lang::from_tag("zh-Hans-CN"), Lang::Zh);
        assert_eq!(Lang::from_tag("zh-SG"), Lang::Zh);
        assert_eq!(Lang::from_tag("ja-JP"), Lang::Ja);
        assert_eq!(Lang::from_tag("pt-BR"), Lang::Pt);
        assert_eq!(Lang::from_tag("pt-PT"), Lang::Pt);
        assert_eq!(Lang::from_tag("uk-UA"), Lang::Uk);
        assert_eq!(Lang::from_tag("en-AU"), Lang::En);
        assert_eq!(Lang::from_tag("it-IT"), Lang::En);
        assert_eq!(Lang::from_tag("id-ID"), Lang::Id);
        assert_eq!(Lang::from_tag("vi-VN"), Lang::Vi);
        assert_eq!(Lang::from_tag(""), Lang::En);
    }

    #[test]
    fn chinese_script_precedes_region() {
        assert_eq!(Lang::from_tag("zh-Hans-HK"), Lang::Zh);
        assert_eq!(Lang::from_tag("ZH_hAnT_CN"), Lang::ZhTw);
        assert_eq!(Lang::from_tag("zh-MO"), Lang::ZhTw);
        assert_eq!(Lang::from_tag("zh-CN-x-hant"), Lang::Zh);
    }

    #[test]
    fn codes_round_trip_through_serde() {
        for lang in Lang::ALL {
            let json = serde_json::to_string(&lang).unwrap();
            assert_eq!(json, format!("\"{}\"", lang.code()));
            assert_eq!(serde_json::from_str::<Lang>(&json).unwrap(), lang);
            assert_eq!(Lang::from_tag(lang.code()), lang);
        }
    }
}
