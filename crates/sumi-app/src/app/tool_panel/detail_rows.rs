//! Controls inside the brush shape and texture disclosures.
use crate::i18n::tr;
use crate::ui::{
    paint::{self, r},
    theme::{self as t, Metrics},
    widgets::{self, DropItem},
};
use eframe::egui::{Id, Ui, pos2};
use sumi_core::{
    BrushParams, ToolKind,
    brush::ShapeKind,
    scatter::{AngleControl, ScatterParams},
};

pub(super) struct DetailRows<'a> {
    pub ui: &'a mut Ui,
    pub m: Metrics,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub section: &'static str,
}

impl DetailRows<'_> {
    fn bar(
        &mut self,
        label: &str,
        v: f32,
        lo: f32,
        hi: f32,
        suffix: &str,
        enabled: bool,
    ) -> Option<f32> {
        let s = self.m.scale;
        let left = (94.0 * s).max(paint::text_width(self.ui.ctx(), label, self.m.font) + 6.0 * s);
        let y = self.y;
        self.y += (19.0 * s).round();
        paint::text_at(
            self.ui.painter(),
            self.x + 3.0 * s,
            y + 7.5 * s,
            label,
            self.m.font,
            if enabled { t::TEXT } else { t::TEXT_DISABLED },
        );
        widgets::value_bar(
            self.ui,
            r(self.x + left, y, self.w - left - 3.0 * s, 15.0 * s),
            Id::unique((self.section, label)),
            (v - lo) / (hi - lo),
            &format!("{v:.0}{suffix}"),
            enabled,
            &self.m,
        )
        .map(|f| (lo + f * (hi - lo)).round())
    }

    fn fraction(&mut self, label: &str, field: &mut f32, lo: f32, hi: f32) {
        if let Some(v) = self.bar(label, *field * 100.0, lo, hi, "%", true) {
            *field = v / 100.0;
        }
    }

    fn check(&mut self, label: &str, value: &mut bool, enabled: bool) {
        let x = self.x + 12.0 * self.m.scale;
        let (resp, size) = widgets::check_box_lines(
            self.ui,
            pos2(x, self.y),
            label,
            *value,
            enabled,
            Id::unique((self.section, label)),
            &self.m,
            f32::INFINITY,
            paint::WRAP_LINES,
        );
        if resp.clicked() && enabled {
            *value = !*value;
        }
        // a wrapped label pushes the next row down
        let s = self.m.scale;
        self.y += (19.0 * s).round().max(size.y + (4.0 * s).round());
    }

    fn direction(&mut self, label: &str, index: usize, random: bool) -> Option<usize> {
        let s = self.m.scale;
        let names = [tr("无"), tr("自动"), tr("笔尖方向"), tr("随机")];
        let items: Vec<_> = names[..if random { 4 } else { 3 }]
            .iter()
            .map(|n| DropItem::Text((*n).into()))
            .collect();
        paint::text_at(
            self.ui.painter(),
            self.x + 3.0 * s,
            self.y + 9.0 * s,
            label,
            self.m.font,
            t::TEXT,
        );
        let v = widgets::combo(
            self.ui,
            r(self.x + 94.0 * s, self.y, self.w - 97.0 * s, self.m.combo_h),
            Id::unique(if random {
                "sumi-stamp-direction"
            } else {
                "sumi-bristle-direction"
            }),
            names[index],
            &items,
            Some(index),
            true,
            &self.m,
        );
        self.y += self.m.combo_h + 3.0 * s;
        v
    }

    fn placement(&mut self, sc: &mut ScatterParams, picture: bool) {
        let index = match sc.angle_control {
            AngleControl::None => 0,
            AngleControl::Auto => 1,
            AngleControl::Direction => 2,
            AngleControl::Random => 3,
        };
        if let Some(i) = self.direction(tr("角度控制"), index, true) {
            sc.angle_control = [
                AngleControl::None,
                AngleControl::Auto,
                AngleControl::Direction,
                AngleControl::Random,
            ][i];
        }
        if let Some(v) = self.bar(tr("角度"), sc.angle.to_degrees(), -180.0, 180.0, "°", true) {
            sc.angle = v.to_radians();
        }
        self.fraction(tr("角度抖动"), &mut sc.angle_jitter, 0.0, 100.0);
        self.fraction(tr("比例"), &mut sc.scaling, 1.0, 200.0);
        self.fraction(
            tr("大小抖动"),
            &mut sc.size_jitter,
            0.0,
            if picture { 50.0 } else { 100.0 },
        );
        self.fraction(
            tr("间距"),
            &mut sc.spacing,
            1.0,
            if picture { 50.0 } else { 200.0 },
        );
        self.fraction(
            tr("散布"),
            &mut sc.scattering,
            0.0,
            if picture { 50.0 } else { 200.0 },
        );
        if !picture {
            if let Some(v) = self.bar(
                tr("长宽比"),
                sc.ratio.log2() * 100.0,
                -100.0,
                100.0,
                "",
                true,
            ) {
                sc.ratio = 2f32.powf(v / 100.0);
            }
            self.fraction(tr("WH抖动"), &mut sc.ratio_jitter, 0.0, 100.0);
            if let Some(v) = self.bar(tr("数量"), f32::from(sc.count), 1.0, 20.0, "", true) {
                sc.count = v as u8;
            }
            self.fraction(tr("数抖动"), &mut sc.count_jitter, 0.0, 100.0);
            self.check(tr("往全方向散布"), &mut sc.all_directions, true);
            self.check(tr("高斯分布"), &mut sc.gaussian, true);
            self.check(tr("绝对大小"), &mut sc.absolute_size, true);
            self.check(tr("整数坐标"), &mut sc.int_position, true);
        }
        self.check(tr("高品质缩小"), &mut sc.high_quality, true);
        if !picture {
            self.fraction(tr("前景色到背景色抖动"), &mut sc.fg_bg_jitter, 0.0, 100.0);
            self.fraction(tr("色相抖动"), &mut sc.hue_jitter, 0.0, 100.0);
            self.fraction(tr("饱和度抖动"), &mut sc.sat_jitter, 0.0, 100.0);
            self.fraction(tr("明度抖动"), &mut sc.bri_jitter, 0.0, 100.0);
        }
    }

    pub fn grain(&mut self, b: &mut BrushParams, texture: bool) {
        if texture {
            if let Some(tx) = &mut b.texture {
                if tx.name.is_some()
                    && let Some(v) =
                        self.bar(tr("比例"), f32::from(tx.scale), 10.0, 500.0, "%", true)
                {
                    tx.scale = v as u16;
                }
                self.fraction(tr("飞白笔压"), &mut b.details.scratch_pressure, 0.0, 100.0);
                self.check(tr("翻转浓淡"), &mut b.details.invert_texture, true);
                self.check(
                    tr("透明色时翻转浓淡"),
                    &mut b.details.invert_texture_transparent,
                    true,
                );
            }
        } else if (b.tool == ToolKind::Scatter || b.details.image_shape)
            && let Some(sc) = &mut b.scatter
        {
            let before = sc.clone();
            self.placement(sc, b.details.image_shape);
            if !b.details.image_shape {
                self.check(tr("应用到每一个形状"), &mut sc.each_shape, true);
                if *sc != before {
                    b.details.scatter_placement = true;
                }
            }
        } else if let Some(sh) = &mut b.shape {
            match sh.kind {
                ShapeKind::Bristle => {
                    self.fraction(tr("笔毛"), &mut sh.bristle.hair_size, 0.0, 100.0);
                    self.fraction(tr("最小笔毛"), &mut sh.bristle.hair_min, 0.0, 100.0);
                    self.fraction(tr("离散"), &mut sh.bristle.randomize, 0.0, 20.0);
                    if let Some(i) =
                        self.direction(tr("方向"), usize::from(sh.bristle.direction.min(2)), false)
                    {
                        sh.bristle.direction = i as u8;
                    }
                    self.check(tr("检测折回"), &mut b.details.detect_turn, true);
                }
                ShapeKind::Blot => {
                    if let Some(v) =
                        self.bar(tr("比例"), f32::from(sh.scale), 10.0, 500.0, "%", true)
                    {
                        sh.scale = v as u16;
                    }
                    self.check(tr("翻转浓淡"), &mut b.details.invert_blot, true);
                    self.check(
                        tr("透明色时翻转浓淡"),
                        &mut b.details.invert_blot_transparent,
                        true,
                    );
                    // Unset (older sumi brushes) renders with the exact
                    // centre, which is SAI's sharp kernel: shown as on.
                    let mut sharp = b.details.sharp_blot != Some(false);
                    let before = sharp;
                    self.check(tr("清晰洇染"), &mut sharp, true);
                    if sharp != before {
                        b.details.sharp_blot = Some(sharp);
                    }
                }
            }
        }
    }

    pub fn effects(&mut self, b: &mut BrushParams) {
        if b.tool == ToolKind::Blur {
            self.fraction(tr("模糊宽度"), &mut b.details.blur_width, 0.0, 50.0);
            self.check(
                tr("笔压控制模糊宽度"),
                &mut b.details.blur_width_by_pressure,
                true,
            );
        } else if b.tool == ToolKind::Smudge {
            self.check(tr("着色"), &mut b.details.smudge_coloring, true);
            if let Some(v) = self.bar(
                tr("着色量"),
                b.details.smudge_color * 100.0,
                0.0,
                100.0,
                "%",
                b.details.smudge_coloring,
            ) {
                b.details.smudge_color = v / 100.0;
            }
            self.fraction(tr("非着色笔压"), &mut b.details.smudge_uncolor, 0.0, 100.0);
        }
    }
}
