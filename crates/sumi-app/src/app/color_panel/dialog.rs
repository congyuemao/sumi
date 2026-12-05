use eframe::egui::{self, Id, Rect, pos2, vec2};
use sumi_core::Color;

use super::{App, ColorDialog, ColorTarget};
use crate::i18n::{tr, trc};
use crate::ui::color::{self as col, c32};
use crate::ui::config::HsvMode;
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::{self, r};
use crate::ui::theme as t;

impl ColorDialog {
    fn new(rgb: Color, target: ColorTarget, mode: HsvMode) -> Self {
        let (h, s, v) = mode.components(rgb.to_f32());
        Self {
            target,
            original: rgb,
            rgb,
            components: [h, s, v],
            hex: format!("{:02X}{:02X}{:02X}", rgb.0[0], rgb.0[1], rgb.0[2]),
        }
    }

    fn update_components(&mut self, mode: HsvMode) {
        let (h, s, v) = mode.components(self.rgb.to_f32());
        self.components = [h, s, v];
    }

    fn channel_color(&self, mode: HsvMode, channel: usize, fraction: f32) -> [f32; 3] {
        if channel < 3 {
            let mut rgb = self.rgb.to_f32();
            rgb[channel] = fraction;
            rgb
        } else {
            let mut hsv = self.components;
            hsv[channel - 3] = if channel == 3 {
                fraction * 359.0
            } else {
                fraction
            };
            mode.rgb(hsv[0], hsv[1], hsv[2])
        }
    }

    fn parse_hex(&self) -> Option<Color> {
        // SAI 2 reads the hex colour as a base-16 integer capped at 0xffffff.
        // sumi also accepts the core parser's optional leading '#'.
        let digits = self.hex.trim();
        let digits = digits.strip_prefix('#').unwrap_or(digits);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digits = digits.trim_start_matches('0');
        if digits.len() > 6 {
            return Some(Color::WHITE);
        }
        format!("{digits:0>6}").parse().ok()
    }
}

impl App {
    pub(crate) fn edit_foreground(&mut self) {
        // Sumi retains the selected coordinates when several hues encode the same RGB.
        let components = self.color_components().into();
        let mut draft = ColorDialog::new(self.color, ColorTarget::Foreground, self.ui_cfg.hsv_mode);
        draft.components = components;
        self.color_ui.dialog = Some(draft);
    }

    pub(crate) fn edit_background(&mut self) {
        self.color_ui.dialog = Some(ColorDialog::new(
            self.bg_color,
            ColorTarget::Background,
            self.ui_cfg.hsv_mode,
        ));
    }

    pub(in crate::app) fn edit_canvas_color(&mut self) {
        self.color_ui.dialog = Some(ColorDialog::new(
            self.doc.editor.document().canvas_background().color,
            ColorTarget::Canvas,
            self.ui_cfg.hsv_mode,
        ));
    }

    pub(in crate::app) fn color_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.color_ui.dialog.take() else {
            return;
        };
        let m = self.metrics;
        let s = m.scale;
        let mode = self.ui_cfg.hsv_mode;
        let hex_id = Id::unique("sumi-color-hex");
        let title = match draft.target {
            ColorTarget::Background => tr("背景色"),
            ColorTarget::Foreground => tr("前景色"),
            ColorTarget::Canvas => tr("设置画布的背景颜色"),
        };
        // SAI 2 uses an 80-wide hex field, a 100×40 preview,
        // and six 200-wide sliders with numeric fields. Outer margins and
        // row spacing are sumi approximations (unconfirmed at 100%).
        let last = if mode == HsvMode::Hsl {
            trc("hsl", "亮度")
        } else {
            trc("hsv", "明度")
        };
        let labels = [tr("红"), tr("绿"), tr("蓝"), tr("色相"), tr("饱和度"), last];
        // everything right of the labels moves over for a longer language
        let e = dlg::left_labels(ctx, &[&labels[..], &[tr("十六进制")]].concat(), 63.0, &m);
        let answer = dlg::show(
            ctx,
            "sumi-color-dialog",
            title,
            vec2(346.0 + e, 277.0),
            true,
            &m,
            |ui, c| {
                let rect =
                    |x: f32, y, w, h| r(c.min.x + (x + e) * s, c.min.y + y * s, w * s, h * s);
                let hex = rect(68.0, 12.0, 80.0, 21.0);
                dlg::label_right(ui, hex.left() - 5.0 * s, hex.center().y, tr("十六进制"), &m);
                dlg::focus_once(ui, hex_id, draft.hex.len());
                if dlg::text_box(ui, hex, hex_id, &mut draft.hex, false, &m).changed()
                    && let Some(rgb) = draft.parse_hex()
                {
                    draft.rgb = rgb;
                    draft.update_components(mode);
                }
                let preview = rect(221.0, 5.0, 100.0, 40.0);
                paint::sai_box(ui.painter(), preview, &paint::SUNKEN);
                let inner = preview.shrink(2.0);
                // Show the edited colour on the left and the original on the right, as in SAI 2.
                paint::fill(ui.painter(), inner, c32(draft.original.to_f32()));
                paint::fill(
                    ui.painter(),
                    Rect::from_min_max(inner.min, pos2(inner.center().x, inner.max.y)),
                    c32(draft.rgb.to_f32()),
                );
                for (i, label) in labels.into_iter().enumerate() {
                    let y = 49.0 + i as f32 * 24.0 + if i >= 3 { 5.0 } else { 0.0 };
                    let numeric = rect(282.0, y, 39.0, 21.0);
                    let bar = rect(69.0, y + 2.0, 200.0, 13.0);
                    dlg::label_right(ui, bar.left() - 5.0 * s, numeric.center().y, label, &m);
                    let max = [255.0, 255.0, 255.0, 359.0, 100.0, 100.0][i];
                    let value = match i {
                        0..=2 => f32::from(draft.rgb.0[i]),
                        3 => draft.components[0].round().rem_euclid(360.0),
                        _ => (draft.components[i - 3] * 100.0).round(),
                    };
                    let stops = std::array::from_fn::<_, 25, _>(|j| {
                        c32(draft.channel_color(mode, i, j as f32 / 24.0))
                    });
                    let dragged = Self::gradient_bar(
                        ui,
                        bar,
                        s,
                        &stops,
                        value / max,
                        Id::unique(("color-dialog-bar", i)),
                    );
                    let typed = dlg::number_box(
                        ui,
                        numeric,
                        Id::unique(("color-dialog-value", i)),
                        f64::from(value),
                        0,
                        &m,
                    )
                    .filter(|v| v.is_finite())
                    .map(|v| v as f32);
                    if let Some(value) = typed.or_else(|| dragged.map(|f| f * max)) {
                        let value = value.round().clamp(0.0, max);
                        draft.rgb = Color(col::to_u8(draft.channel_color(mode, i, value / max)));
                        if i < 3 {
                            draft.update_components(mode);
                        } else {
                            draft.components[i - 3] = if i == 3 { value } else { value / max };
                        }
                        let [r, g, b] = draft.rgb.0;
                        draft.hex = format!("{r:02X}{g:02X}{b:02X}");
                    }
                }
                let valid = draft.parse_hex().is_some();
                if !valid {
                    paint::text_at(
                        ui.painter(),
                        hex.left(),
                        hex.bottom() + 7.0 * s,
                        tr("请输入十六进制数字"),
                        m.font,
                        t::TEXT,
                    );
                }
                dlg::footer(ui, c, &m, &[(tr("确定"), valid), (tr("取消"), true)])
                    .map(|i| if i == 0 { Answer::Ok } else { Answer::Cancel })
            },
        );
        match answer {
            Some(Answer::Ok) if draft.parse_hex().is_some() => {
                match draft.target {
                    ColorTarget::Background => self.bg_color = draft.rgb,
                    ColorTarget::Foreground => {
                        self.color = draft.rgb;
                        self.color_ui.components = draft.components.into();
                        self.color_ui.seen = Some((mode, draft.rgb));
                        self.transparent_paint = false;
                    }
                    ColorTarget::Canvas => {
                        // Apply the custom RGB with the original canvas background mode, as in SAI 2.
                        let mut background = self.doc.editor.document().canvas_background();
                        if background.color != draft.rgb {
                            background.color = draft.rgb;
                            self.apply(sumi_core::Command::SetCanvasBackground { background });
                        }
                    }
                }
            }
            Some(Answer::Cancel) => {}
            _ => {
                self.color_ui.dialog = Some(draft);
                return;
            }
        }
        dlg::reset_focus(ctx, &[hex_id]);
    }
}
