use eframe::egui::{self, Id, pos2, vec2};
use sumi_core::{Command, LayerId};

use crate::app::App;
use crate::i18n::tr;
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::{self, r};
use crate::ui::theme as t;
use crate::ui::widgets;

impl App {
    pub(super) fn grow_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.doc.grow_dlg.take() else {
            return;
        };
        let m = self.metrics;
        let s = m.scale;
        let q = |v: f32| (v * s).round();
        let (title, height) = if d.feather {
            (tr("羽化选区（sumi）"), 142.0)
        } else if d.grow {
            (tr("扩展选区"), 142.0)
        } else {
            (tr("收缩选区"), 164.0)
        };
        // the check boxes after the (shifted) slider end inside the window
        let label = if d.feather {
            tr("半径：")
        } else {
            tr("宽度：")
        };
        let e = dlg::label_room(ctx, &[label], 36.0, &m)
            + dlg::label_room(
                ctx,
                &[tr("应用到画布边界线"), tr("调整滑块时更新预览")],
                262.0 - dlg::letter(ctx, &m),
                &m,
            );
        let answer = dlg::show(
            ctx,
            "sumi-grow",
            title,
            vec2(346.0 + e, height),
            false,
            &m,
            |ui, c| {
                let dx = dlg::label_shift(ui, &[label], &m);
                let track = r(
                    c.min.x + q(54.0) + dx,
                    c.min.y + q(25.0),
                    q(250.0) - dx,
                    2.0,
                );
                paint::text_at(
                    ui.painter(),
                    c.min.x + q(13.0),
                    track.min.y + 1.0,
                    label,
                    m.font,
                    t::TEXT,
                );
                let frac = (d.pixels as f32 - 1.0) / 99.0;
                if let Some(f) = dlg::filter_slider(
                    ui,
                    track,
                    Id::unique("grow-w"),
                    tr("(1～100)"),
                    &d.pixels.to_string(),
                    frac,
                    &m,
                ) {
                    d.pixels = (1.0 + f * 99.0).round() as u32;
                }
                let mut y = c.min.y + q(49.0);
                if !d.grow {
                    let (edge, _) = widgets::check_box(
                        ui,
                        pos2(c.min.x + q(50.0) + dx, y),
                        tr("应用到画布边界线"),
                        self.ui_cfg.shrink_canvas_border,
                        true,
                        Id::unique("grow-edge"),
                        &m,
                    );
                    if edge.clicked() {
                        self.ui_cfg.shrink_canvas_border = !self.ui_cfg.shrink_canvas_border;
                    }
                    y += q(22.0);
                }
                widgets::check_box(
                    ui,
                    pos2(c.min.x + q(50.0) + dx, y),
                    tr("调整滑块时更新预览"),
                    false,
                    false,
                    Id::unique("grow-live"),
                    &m,
                );
                let fy = c.max.y - q(34.0) + 1.0 + q(6.0) + q(3.0);
                widgets::check_box(
                    ui,
                    pos2(c.min.x + q(13.0), fy),
                    tr("预览"),
                    false,
                    false,
                    Id::unique("grow-preview"),
                    &m,
                );
                dlg::ok_cancel(ui, c, &m)
            },
        );
        match answer {
            Some(Answer::Ok) if d.feather => self.feather_selection(d.pixels),
            Some(Answer::Ok) if !d.grow => {
                self.shrink_selection(d.pixels, self.ui_cfg.shrink_canvas_border)
            }
            Some(Answer::Ok) => self.grow_selection(d.pixels, d.grow),
            Some(Answer::Cancel) => {}
            None => self.doc.grow_dlg = Some(d),
        }
    }

    pub fn open_layer_props(&mut self, id: LayerId) {
        if let Ok(l) = self.doc.editor.document().layer(id) {
            self.doc.layer_ui.props = Some(crate::layers::LayerProperties {
                id,
                name: l.props.name.clone(),
                symmetry: l.symm.as_ref().map(|r| (r.divisions, r.mirror)),
            });
        }
    }

    pub(super) fn layer_props_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut props) = self.doc.layer_ui.props.take() else {
            return;
        };
        let editable = self.ruler_editable(props.id, false);
        let m = self.metrics;
        let s = m.scale;
        let q = |v: f32| (v * s).round();
        let e = dlg::left_labels(ctx, &[tr("图层名称："), tr("分割数：")], 69.0, &m);
        let answer = dlg::show(
            ctx,
            "sumi-layer-props",
            tr("图层属性"),
            vec2(
                299.0 + e,
                if props.symmetry.is_some() {
                    158.0
                } else {
                    108.0
                },
            ),
            true,
            &m,
            |ui, c| {
                let h = q(21.0);
                dlg::label_right(
                    ui,
                    c.min.x + q(69.0 + e),
                    c.min.y + q(12.0) + h / 2.0,
                    tr("图层名称："),
                    &m,
                );
                let field = Id::unique("lp-name");
                dlg::focus_once(ui, field, props.name.chars().count());
                dlg::text_box(
                    ui,
                    r(c.min.x + q(75.0 + e), c.min.y + q(12.0), q(204.0), h),
                    field,
                    &mut props.name,
                    false,
                    &m,
                );
                if let Some((count, mirror)) = props.symmetry.as_mut() {
                    dlg::label_right(
                        ui,
                        c.min.x + q(69. + e),
                        c.min.y + q(53.),
                        tr("分割数："),
                        &m,
                    );
                    ui.add_enabled_ui(editable, |ui| {
                        if let Some(value) = dlg::number_box(
                            ui,
                            r(c.min.x + q(75. + e), c.min.y + q(42.), q(58.), h),
                            Id::unique("lp-symm-count"),
                            f64::from(*count),
                            0,
                            &m,
                        )
                        .filter(|v| v.is_finite())
                        {
                            *count = value.round().clamp(1., 20.) as u8;
                        }
                    });
                    if widgets::check_box(
                        ui,
                        pos2(c.min.x + q(75. + e), c.min.y + q(78.)),
                        tr("轴对称"),
                        *mirror,
                        editable,
                        Id::unique("lp-symm-mirror"),
                        &m,
                    )
                    .0
                    .clicked()
                    {
                        *mirror = !*mirror;
                    }
                }
                dlg::ok_cancel(ui, c, &m)
            },
        );
        match answer {
            Some(a) => {
                dlg::reset_focus(ctx, &[Id::unique("lp-name")]);
                if a == Answer::Ok {
                    let id = props.id;
                    let n = props.name.trim();
                    if !n.is_empty()
                        && self
                            .doc
                            .editor
                            .document()
                            .layer(id)
                            .is_ok_and(|l| l.props.name != n)
                    {
                        self.rename_layer(id, n.to_owned());
                    }
                    if let Some((divisions, mirror)) = props.symmetry
                        && let Ok(layer) = self.doc.editor.document().layer(id)
                        && let Some(r) = layer.symm.as_deref()
                        && (r.divisions != divisions || r.mirror != mirror)
                        && self.ruler_editable(id, false)
                    {
                        let mut ruler = r.clone();
                        ruler.divisions = divisions;
                        ruler.mirror = mirror;
                        self.apply(Command::SetSymmetryRuler { layer: id, ruler });
                    }
                }
            }
            None => self.doc.layer_ui.props = Some(props),
        }
    }
}
