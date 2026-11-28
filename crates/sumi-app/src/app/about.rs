//! 其他 → 关于 sumi (sumi's own; SAI 2 has no About window): the version,
//! that sumi is not SAI, and the full license texts — sumi's, the code
//! adapted from other projects (THIRD-PARTY-NOTICES.md) and every Rust crate
//! compiled in (`third-party-licenses.txt.gz`, written by
//! `scripts/third_party_licenses.py --embed`).

use std::io::Read;
use std::sync::OnceLock;

use eframe::egui::{self, Color32, vec2};

use super::App;
use crate::i18n::{tr, trf};
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint;
use crate::ui::theme as t;

const LICENSE: &str = include_str!("../../../../LICENSE");
const NOTICES: &str = include_str!("../../../../THIRD-PARTY-NOTICES.md");
const CRATES_GZ: &[u8] = include_bytes!("../../third-party-licenses.txt.gz");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    License,
    Adapted,
    Crates,
}

pub struct About {
    pub page: Page,
}

/// The crates' license texts, unpacked on first view (2.5 MB).
pub fn crate_licenses() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        let mut text = String::new();
        if let Err(e) = flate2::read::GzDecoder::new(CRATES_GZ).read_to_string(&mut text) {
            text = format!("{e}");
        }
        text
    })
}

/// How many crates the embedded list names (the index lines before the
/// first license text).
pub fn crate_count() -> usize {
    static COUNT: OnceLock<usize> = OnceLock::new();
    *COUNT.get_or_init(|| {
        crate_licenses()
            .split("Index\n-----\n")
            .nth(1)
            .map_or(0, |rest| rest.lines().take_while(|l| !l.is_empty()).count())
    })
}

pub fn page_lines(page: Page) -> &'static [&'static str] {
    static LINES: [OnceLock<Vec<&'static str>>; 3] =
        [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    let (slot, text) = match page {
        Page::License => (&LINES[0], LICENSE),
        Page::Adapted => (&LINES[1], NOTICES),
        Page::Crates => (&LINES[2], crate_licenses()),
    };
    slot.get_or_init(|| text.lines().collect())
}

impl App {
    pub fn open_about(&mut self) {
        self.about = Some(About {
            page: Page::License,
        });
    }

    pub fn about_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.about.take() else {
            return;
        };
        let m = self.metrics;
        let s = m.scale;
        let answer = dlg::show(
            ctx,
            "sumi-about",
            tr("关于 sumi"),
            vec2(620., 520.),
            true,
            &m,
            |ui, c| {
                let x = c.min.x + (12.0 * s).round();
                let width = c.width() - (24.0 * s).round();
                let mut y = c.min.y + (10.0 * s).round();
                let title = format!("sumi {}", env!("CARGO_PKG_VERSION"));
                paint::bold_text_in(
                    ui.painter(),
                    egui::Rect::from_min_size(egui::pos2(x, y), vec2(width, 18.0 * s)),
                    &title,
                    m.font,
                    t::TEXT,
                );
                y += (24.0 * s).round();
                for line in [
                    tr("可读写 PaintTool SAI 2 文件的绘画软件。"),
                    tr(
                        "sumi 是独立开发的开源软件，并非 SYSTEMAX 的产品，与 PaintTool SAI 官方无关。",
                    ),
                    tr("以 MIT 许可证发布。以下为 sumi 及其所用第三方代码的许可证。"),
                ] {
                    y += dlg::note(ui, egui::pos2(x, y), width, line, t::TEXT, &m);
                    y += (4.0 * s).round();
                }
                y += (4.0 * s).round();
                let crates = trf("Rust 库（{count} 个）", &[("count", &crate_count())]);
                let tabs = [
                    (Page::License, tr("sumi 的许可证")),
                    (Page::Adapted, tr("移植的代码")),
                    (Page::Crates, crates.as_str()),
                ];
                let (bw, bh, gap) = ((150.0 * s).round(), (21.0 * s).round(), (6.0 * s).round());
                for (i, (page, label)) in tabs.iter().enumerate() {
                    let rect = paint::r(x + i as f32 * (bw + gap), y, bw, bh);
                    let id = egui::Id::unique(("about-page", i));
                    if dlg::text_button(ui, rect, label, d.page != *page, id, &m) {
                        d.page = *page;
                    }
                }
                y += bh + (8.0 * s).round();
                let text = egui::Rect::from_min_max(
                    egui::pos2(x, y),
                    egui::pos2(x + width, c.max.y - (44.0 * s).round()),
                );
                ui.painter().rect_filled(text, 0.0, Color32::WHITE);
                ui.painter().rect_stroke(
                    text,
                    0.0,
                    egui::Stroke::new(1.0, t::SEPARATOR),
                    egui::StrokeKind::Inside,
                );
                let lines = page_lines(d.page);
                let font = egui::FontId::monospace(m.font);
                let row = ui.fonts_mut(|f| f.row_height(&font));
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(text.shrink(3.0 * s)),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        egui::ScrollArea::both()
                            .id_salt(("about-text", d.page as u8))
                            .auto_shrink(false)
                            .show_rows(ui, row, lines.len(), |ui, range| {
                                for line in &lines[range] {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(*line)
                                                .font(font.clone())
                                                .color(Color32::BLACK),
                                        )
                                        .wrap_mode(egui::TextWrapMode::Extend),
                                    );
                                }
                            });
                    },
                );
                dlg::footer(ui, c, &m, &[("OK", true)]).map(|_| Answer::Ok)
            },
        );
        if answer.is_none() {
            self.about = Some(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn license_texts_are_embedded() {
        assert!(LICENSE.starts_with("MIT License"));
        assert!(NOTICES.contains("GrazySAI"));
        let crates = crate_licenses();
        assert!(
            crates.starts_with("Third-party licenses"),
            "{}",
            &crates[..80.min(crates.len())]
        );
        assert!(crate_count() > 100);
        for name in ["eframe ", "egui ", "wgpu ", "flate2 ", "rmcp "] {
            assert!(
                crates.contains(&format!("\n{name}")),
                "{name}is missing from the embedded licenses"
            );
        }
        assert!(page_lines(Page::Crates).len() > 1000);
    }
}
