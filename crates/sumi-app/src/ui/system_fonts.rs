//! The desktop's own fonts on Linux, chosen by fontconfig.
//!
//! eframe already looks up a system font for a character no installed font
//! has. That alone would mix egui's Latin letters with whichever Chinese
//! font turns up first, and it takes a variable font at its default weight,
//! which is Thin for Noto Sans CJK. So sumi asks for the desktop's
//! sans-serif font of the interface language and puts it in front.

use crate::i18n::Lang;
use std::path::PathBuf;

/// One font face as fontconfig names it.
#[derive(Debug, PartialEq)]
pub struct Face {
    pub path: PathBuf,
    pub index: u32,
    /// Draw it at regular weight: a variable font's default can be Thin.
    pub variable: bool,
}

/// The fonts to put in front, first first: the interface language's, then
/// Simplified Chinese for the names of layers and files.
pub fn faces(lang: Lang) -> Vec<Face> {
    let mut found: Vec<Face> = Vec::new();
    for tag in [tag(lang), "zh-cn", "ko"] {
        if let Some(face) = matching(tag)
            && !found.contains(&face)
        {
            found.push(face);
        }
    }
    found
}

/// fontconfig's name of a language.
fn tag(lang: Lang) -> &'static str {
    match lang {
        Lang::Zh => "zh-cn",
        other => other.code(),
    }
}

/// The desktop's sans-serif font for a language, when it covers it.
fn matching(tag: &str) -> Option<Face> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", FORMAT, &format!("sans-serif:lang={tag}")])
        .output()
        .ok()?;
    parse(&String::from_utf8_lossy(&out.stdout), tag)
}

const FORMAT: &str = "%{file}\n%{index}\n%{variable}\n%{lang}\n";

/// fc-match always answers with some font: without a Chinese one that is
/// the default Latin font, so its list of languages decides.
fn parse(answer: &str, tag: &str) -> Option<Face> {
    let mut lines = answer.lines();
    let path = PathBuf::from(lines.next().filter(|p| !p.is_empty())?);
    let index: u32 = lines.next()?.parse().ok()?;
    let variable = lines.next()? == "True";
    lines
        .next()?
        .split('|')
        .any(|l| l.eq_ignore_ascii_case(tag))
        .then_some(Face {
            path,
            // the upper half numbers a named style of a variable font
            index: index & 0xffff,
            variable: variable || index > 0xffff,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_name_a_face_that_covers_the_language() {
        let noto = "/usr/share/fonts/NotoSansCJK-Regular.ttc\n2\nFalse\nen|ja|zh-cn|zh-sg\n";
        assert_eq!(
            parse(noto, "zh-cn"),
            Some(Face {
                path: "/usr/share/fonts/NotoSansCJK-Regular.ttc".into(),
                index: 2,
                variable: false,
            })
        );
        // no Chinese font installed: the default font is not one
        assert_eq!(
            parse("/f/DejaVuSans.ttf\n0\nFalse\nde|en|uk\n", "zh-cn"),
            None
        );
        assert_eq!(parse("", "zh-cn"), None);
        // the fourth named style of the third face of a variable font
        let named = parse("/f/NotoSansCJK-VF.ttc\n262146\nFalse\nzh-cn\n", "zh-cn").unwrap();
        assert_eq!((named.index, named.variable), (2, true));
    }
}
