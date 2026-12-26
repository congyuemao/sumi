//! Paper texture and special-effect controls.

use crate::app::App;
use crate::i18n::{tr, trc, trf};
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets::{self, DropItem};
use eframe::egui::{self, Id, Ui, pos2};
use sumi_core::{Command, LayerInfo, LayerKind};

/// Which controls of the 特殊效果 section a layer can use. They follow what
/// the engine draws (`apply_effects` in sumi-core's `document.rs`), so no
/// control is offered that would change nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EffectKinds {
    /// 纸张质感: every layer with a picture of its own, and folders that
    /// are composited as one picture (not pass-through ones).
    paper: bool,
    /// 颜色二值化: every layer with a picture of its own.
    binary: bool,
    /// 水彩边界: raster layers only.
    fringe: bool,
}

impl EffectKinds {
    fn of(info: &LayerInfo) -> Self {
        let raster = info.kind == LayerKind::Raster;
        let picture = raster || info.paths.is_some() || info.text.is_some();
        Self {
            paper: picture || (info.kind == LayerKind::Folder && !info.pass_through),
            binary: picture,
            fringe: raster,
        }
    }
}

/// The expanded 特殊效果 section: the layer's paper texture (drawn), and
/// the layer effect (水彩边界 or 颜色二值化).
/// Returns the bottom.
pub(super) fn effects(
    app: &mut App,
    ui: &mut Ui,
    x: f32,
    y: f32,
    right: f32,
    info: &LayerInfo,
) -> f32 {
    let m = app.metrics;
    let s = m.scale;
    let p = ui.painter().clone();
    // SAI's 48 px label column, wider for a longer language (at most half
    // the box, with a letter's gap before the controls); longer labels are
    // fitted
    let col = paint::label_column(
        ui.ctx(),
        &[
            tr("纸张质感"),
            tr("强度"),
            tr("比例"),
            trc("layer_effects", "特殊效果"),
            tr("宽度"),
            tr("阈值"),
        ],
        m.font,
        (48.0 * s).round(),
        (6.0 * s).round(),
        ((right - x) * 0.5).round(),
    );
    let cx = x + col;
    let cw = right - cx;
    let gap = (4.0 * s).round();
    let mut y = y;
    let row = |p: &egui::Painter, label: &str, y: f32, h: f32, on: bool| {
        paint::text_fit(
            p,
            x,
            y + h / 2.0,
            col - (2.0 * s).round(),
            label,
            m.font,
            if on { t::TEXT } else { t::TEXT_DISABLED },
        );
    };
    row(&p, tr("纸张质感"), y, m.combo_h, true);
    // the layer's paper (SAI's papertex folder); slider drags merge into
    // one undo step
    let current = app
        .doc
        .editor
        .document()
        .layer(info.id)
        .ok()
        .and_then(|l| l.props.paper.clone());
    let label = current.as_ref().map_or_else(
        || tr("【无质感】").to_owned(),
        |pp| {
            trf(
                "【{name}】",
                &[("name", &crate::app::assets::asset_label(&pp.name))],
            )
        },
    );
    let kinds = EffectKinds::of(info);
    if let Some((k, papers)) = widgets::combo_lazy(
        ui,
        r(cx, y, cw, m.combo_h),
        Id::unique("sumi-paper"),
        &label,
        || {
            let kind = sumi_core::texture::Kind::Paper;
            let papers = app.assets.picker(&[tr("【无质感】")], &[(kind, "")]);
            let sel = current.as_ref().and_then(|pp| papers.index(kind, &pp.name));
            (papers, Some(sel.unwrap_or(0)))
        },
        kinds.paper,
        &m,
    ) {
        let paper = papers
            .asset(k)
            .map(|(_, name)| sumi_core::layer::PaperTexture {
                name: name.to_owned(),
                strength: current.as_ref().map_or(100, |pp| pp.strength),
                scale: current.as_ref().map_or(100, |pp| pp.scale),
                flag: current.as_ref().map_or(0, |pp| pp.flag),
            });
        app.apply(Command::SetPaper {
            layer: info.id,
            paper,
        });
    }
    y += m.combo_h + gap;
    let on = current.is_some();
    for (i, label) in [tr("强度"), tr("比例")].into_iter().enumerate() {
        row(&p, label, y, m.bar_h, on);
        let w = if i == 0 { cw - (20.0 * s).round() } else { cw };
        let (frac, val) = match &current {
            Some(pp) if i == 0 => (f32::from(pp.strength) / 100.0, pp.strength.to_string()),
            Some(pp) => (
                (f32::from(pp.scale) - 10.0) / 490.0,
                format!("{}%", pp.scale),
            ),
            None => (0.0, String::new()),
        };
        if let Some(f) = widgets::value_bar(
            ui,
            r(cx, y, w, m.bar_h),
            Id::unique(("sumi-fx", label)),
            frac,
            &val,
            on,
            &m,
        ) && let Some(mut pp) = current.clone()
        {
            if i == 0 {
                pp.strength = (f * 100.0).round() as u16;
            } else {
                pp.scale = (10.0 + f * 490.0).round() as u16;
            }
            // a click on the value it has is not a change
            if current.as_ref() != Some(&pp) {
                app.apply_merging(
                    Command::SetPaper {
                        layer: info.id,
                        paper: Some(pp),
                    },
                    widgets::drag_key(
                        ui.ctx(),
                        0x5041_5045_5200 + u64::from(info.id) * 2 + i as u64,
                    ),
                );
            }
        }
        y += m.bar_h + gap;
    }
    // with the paper flag (`ptex`) pen lines also take the paper as they
    // are drawn
    let to_lines = current.as_ref().is_some_and(|pp| pp.flag != 0);
    let (resp, size) = widgets::check_box_lines(
        ui,
        pos2(x, y),
        tr("应用到钢笔线"),
        to_lines,
        current.is_some(),
        Id::unique("sumi-fx-pen"),
        &m,
        right - x,
        paint::WRAP_LINES,
    );
    if resp.clicked()
        && let Some(mut pp) = current.clone()
    {
        pp.flag = u16::from(!to_lines);
        app.apply(Command::SetPaper {
            layer: info.id,
            paper: Some(pp),
        });
    }
    y += size.y.max(m.check) + gap + (4.0 * s).round();
    row(&p, trc("layer_effects", "特殊效果"), y, m.combo_h, true);
    // one effect per layer — 水彩边界 (width 1..=15, strength; raster
    // layers only) or 颜色二值化 (threshold); slider drags merge into one
    // undo step
    let (fringe, binary) = app
        .doc
        .editor
        .document()
        .layer(info.id)
        .map(|l| (l.props.fringe.clone(), l.props.binary.clone()))
        .unwrap_or((None, None));
    // index into `names`; a list without 水彩边界 is mapped below
    let sel = if fringe.is_some() {
        1
    } else if binary.is_some() {
        2
    } else {
        0
    };
    let names = [tr("【无效果】"), tr("水彩边界"), tr("颜色二值化")];
    let offered: &[usize] = if kinds.fringe { &[0, 1, 2] } else { &[0, 2] };
    let items: Vec<DropItem> = offered
        .iter()
        .map(|&n| DropItem::Text(names[n].into()))
        .collect();
    if let Some(k) = widgets::combo(
        ui,
        r(cx, y, cw, m.combo_h),
        Id::unique("sumi-effect"),
        names[sel],
        &items,
        offered.iter().position(|&n| n == sel),
        kinds.binary,
        &m,
    ) && let Some(&k) = offered.get(k)
        && k != sel
    {
        let (f, b) = match k {
            1 => (
                Some(sumi_core::layer::Fringe {
                    kind: "watr".into(),
                    width: 2,
                    strength: 100,
                }),
                None,
            ),
            2 => (
                None,
                Some(sumi_core::layer::BinaryColor {
                    threshold: 50,
                    extra: 0,
                }),
            ),
            _ => (None, None),
        };
        app.apply(Command::SetLayerEffect {
            layer: info.id,
            fringe: f,
            binary: b,
        });
    }
    y += m.combo_h + gap;
    // two value rows: 宽度 / 强度 for the fringe, 阈值 for binary color
    let rows: [(&str, f32, String, bool); 2] = match (&fringe, &binary) {
        (Some(f), _) => [
            (
                tr("宽度"),
                (f32::from(f.width) - 1.0) / 14.0,
                f.width.to_string(),
                true,
            ),
            (
                tr("强度"),
                f32::from(f.strength) / 100.0,
                f.strength.to_string(),
                true,
            ),
        ],
        (None, Some(b)) => [
            (
                tr("阈值"),
                b.threshold as f32 / 100.0,
                b.threshold.to_string(),
                true,
            ),
            ("", 0.0, String::new(), false),
        ],
        _ => [
            ("", 0.0, String::new(), false),
            (tr("强度"), 0.0, String::new(), false),
        ],
    };
    for (i, (label, frac, val, on)) in rows.into_iter().enumerate() {
        row(&p, label, y, m.bar_h, on);
        if let Some(v) = widgets::value_bar(
            ui,
            r(cx, y, cw - (20.0 * s).round(), m.bar_h),
            Id::unique(("sumi-fx2", i)),
            frac,
            &val,
            on,
            &m,
        ) {
            let (mut f, mut b) = (fringe.clone(), binary.clone());
            if let Some(f) = &mut f {
                if i == 0 {
                    f.width = (1.0 + v * 14.0).round() as u16;
                } else {
                    f.strength = (v * 100.0).round() as u16;
                }
            } else if let Some(b) = &mut b {
                b.threshold = (v * 100.0).round() as u32;
            }
            if (&f, &b) != (&fringe, &binary) {
                app.apply_merging(
                    Command::SetLayerEffect {
                        layer: info.id,
                        fringe: f,
                        binary: b,
                    },
                    widgets::drag_key(
                        ui.ctx(),
                        0x0045_4646_4543_5400 + u64::from(info.id) * 2 + i as u64,
                    ),
                );
            }
        }
        y += m.bar_h + gap;
    }
    y + (2.0 * s).round()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumi_core::{Document, Editor};

    /// The controls offered for each kind of layer, and that the command
    /// behind each offered control is accepted for it.
    #[test]
    fn controls_match_what_each_kind_of_layer_takes() {
        let mut ed = Editor::new(Document::new(32, 32, None).unwrap());
        for cmd in [
            Command::AddFolder {
                name: None,
                above: None,
                parent: None,
                pass_through: false,
            },
            Command::AddFolder {
                name: None,
                above: None,
                parent: None,
                pass_through: true,
            },
        ] {
            ed.apply(cmd).unwrap();
        }
        let infos = ed.document().layer_infos();
        let kinds: Vec<_> = infos.iter().map(|i| (i, EffectKinds::of(i))).collect();
        for (info, k) in &kinds {
            let folder = info.kind == LayerKind::Folder;
            assert_eq!(k.paper, !info.pass_through, "{}", info.name);
            assert_eq!(k.binary, !folder);
            assert_eq!(k.fringe, !folder);
        }
        // a text layer: paper and 二值化, no 水彩边界
        let mut text = infos[0].clone();
        text.kind = LayerKind::Vector;
        text.text = Some("a".into());
        let k = EffectKinds::of(&text);
        assert!(k.paper && k.binary && !k.fringe);
        // a ruler has no picture
        text.text = None;
        let k = EffectKinds::of(&text);
        assert!(!k.paper && !k.binary && !k.fringe);
    }
}
