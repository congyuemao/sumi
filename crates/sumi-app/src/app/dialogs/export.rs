use eframe::egui::{self, Id, pos2, vec2};
use sumi_core::Color;

use crate::app::App;
use crate::i18n::{tr, trf};
use crate::ui::dialog::{self as dlg, Answer};
use crate::ui::paint::r;
use crate::ui::widgets;

impl App {
    pub(super) fn bitmap_dialog(&mut self, ctx: &egui::Context) {
        let Some((format, mut alpha)) = self.bitmap_export.take() else {
            return;
        };
        let m = self.metrics;
        let title = trf(
            "导出 {format}",
            &[("format", &format.extension().to_uppercase())],
        );
        let answer = dlg::show(
            ctx,
            "bitmap-options",
            &title,
            vec2(290.0, 108.0),
            false,
            &m,
            |ui, c| {
                let (response, _) = widgets::check_box(
                    ui,
                    pos2(c.min.x + 16.0 * m.scale, c.min.y + 16.0 * m.scale),
                    tr("保存透明度（32 位）"),
                    alpha,
                    true,
                    Id::unique("bitmap-alpha"),
                    &m,
                );
                if response.clicked() {
                    alpha = !alpha;
                }
                dlg::ok_cancel(ui, c, &m)
            },
        );
        match answer {
            Some(Answer::Ok) => self.export_bitmap(format, alpha),
            Some(_) => {}
            None => self.bitmap_export = Some((format, alpha)),
        }
    }

    pub(super) fn jpeg_dialog(&mut self, ctx: &egui::Context) {
        use sumi_format::Subsampling;
        let Some((mut quality, mut sampling)) = self.jpeg_export.take() else {
            return;
        };
        let m = self.metrics;
        let s = m.scale;
        let preview_id = Id::unique("jpeg-preview");
        // longer languages: the labels and the check box columns grow, and
        // the window with them
        let eq = dlg::left_labels(ctx, &[tr("质量")], 48.0, &m);
        let e = dlg::left_labels(ctx, &[tr("色度抽样"), tr("图像")], 76.0, &m);
        let col = 115.0
            + dlg::label_room(
                ctx,
                &[
                    tr("水平方向"),
                    tr("垂直方向"),
                    tr("原始图像"),
                    tr("JPEG 图像"),
                ],
                87.0,
                &m,
            );
        let answer = dlg::show(
            ctx,
            "jpeg-options",
            tr("JPEG 保存"),
            vec2(418.0 + eq.max(e + 2.0 * (col - 115.0)), 308.0),
            false,
            &m,
            |ui, c| {
                let track = r(
                    c.min.x + (54.0 + eq) * s,
                    c.min.y + 25.0 * s,
                    220.0 * s,
                    2.0,
                );
                dlg::label_right(ui, track.left() - 6.0 * s, track.top(), tr("质量"), &m);
                if let Some(f) = dlg::filter_slider(
                    ui,
                    track,
                    Id::unique("jpeg-quality"),
                    tr("(1～100)"),
                    &quality.to_string(),
                    f32::from(quality - 1) / 99.0,
                    &m,
                ) {
                    quality = (1.0 + 99.0 * f).round() as u8;
                }
                let (mut hor, mut vert) = sampling.axes();
                let y = c.min.y + 45. * s;
                dlg::label_right(
                    ui,
                    c.min.x + (76. + e) * s,
                    y + 17.5 * s,
                    tr("色度抽样"),
                    &m,
                );
                for (col_i, (axis, value, id)) in [
                    (tr("水平方向"), &mut hor, "jpeg-horizontal"),
                    (tr("垂直方向"), &mut vert, "jpeg-vertical"),
                ]
                .into_iter()
                .enumerate()
                {
                    let center =
                        egui::pos2(c.min.x + (86. + e + col_i as f32 * col) * s, y + 10. * s);
                    if widgets::check_box(ui, center, axis, *value, true, Id::unique(id), &m)
                        .0
                        .clicked()
                    {
                        *value = !*value;
                    }
                }
                sampling = Subsampling::from_axes(hor, vert);
                let doc = self.doc.editor.document();
                let key = (
                    self.doc.editor.instance(),
                    self.doc.editor.state_id(),
                    quality,
                    sampling,
                );
                type Preview = ((u64, u64, u8, Subsampling), [egui::TextureHandle; 2]);
                let mut preview = ctx.data_mut(|d| d.get_temp::<Preview>(preview_id));
                if preview.as_ref().is_none_or(|v| v.0 != key) {
                    // Sumi bounds preview work to a centered MCU-aligned crop.
                    let (w, h) = (doc.width.min(384), doc.height.min(128));
                    let (x, y) = ((doc.width - w) / 32 * 16, (doc.height - h) / 32 * 16);
                    let rgba = doc.render_region_rgba8([x, y, x + w, y + h]);
                    let bg = doc.background.unwrap_or(Color::WHITE);
                    let compressed = sumi_format::encode_jpeg_pixels(
                        &rgba,
                        (w, h),
                        bg,
                        doc.resolution,
                        quality,
                        sampling,
                    )
                    .ok()
                    .and_then(|bytes| sumi_core::io::decode_jpeg(&bytes).ok());
                    preview = compressed.map(|(_, _, jpeg)| {
                        let mut original = rgba;
                        for p in original.as_chunks_mut::<4>().0 {
                            let a = u32::from(p[3]);
                            for (c, b) in p[..3].iter_mut().zip(bg.0) {
                                *c = ((u32::from(*c) * a + u32::from(b) * (255 - a) + 127) / 255)
                                    as u8;
                            }
                            p[3] = 255;
                        }
                        let textures = [original, jpeg].map(|pixels| {
                            ctx.load_texture(
                                "JPEG",
                                egui::ColorImage::from_rgba_unmultiplied(
                                    [w as usize, h as usize],
                                    &pixels,
                                ),
                                egui::TextureOptions::NEAREST,
                            )
                        });
                        (key, textures)
                    });
                    if let Some(v) = &preview {
                        ctx.data_mut(|d| d.insert_temp(preview_id, v.clone()));
                    }
                }
                if let Some((_, textures)) = preview {
                    let source_id = preview_id.with("original");
                    let mut original =
                        ctx.data_mut(|d| d.get_temp::<bool>(source_id).unwrap_or(false));
                    let y = c.min.y + 77. * s;
                    dlg::label_right(ui, c.min.x + (76. + e) * s, y + 17.5 * s, tr("图像"), &m);
                    for (i, (label, id)) in [
                        (tr("原始图像"), "jpeg-original"),
                        (tr("JPEG 图像"), "jpeg-compressed"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let at = egui::pos2(c.min.x + (86. + e + col * i as f32) * s, y + 10. * s);
                        if widgets::check_box(
                            ui,
                            at,
                            label,
                            original == (i == 0),
                            true,
                            Id::unique(id),
                            &m,
                        )
                        .0
                        .clicked()
                        {
                            original = i == 0;
                            ctx.data_mut(|d| d.insert_temp(source_id, original));
                        }
                    }
                    let texture = &textures[usize::from(!original)];
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(c.min.x + 8. * s, c.min.y + 103. * s),
                        texture.size_vec2() * s,
                    );
                    ui.painter().image(
                        texture.id(),
                        rect,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        egui::Color32::WHITE,
                    );
                    ui.interact(
                        rect,
                        Id::unique(if original {
                            "jpeg-source-pixels"
                        } else {
                            "jpeg-result-pixels"
                        }),
                        egui::Sense::hover(),
                    );
                }
                dlg::ok_cancel(ui, c, &m)
            },
        );
        if answer.is_some() {
            ctx.data_mut(|d| d.remove::<bool>(preview_id.with("original")));
            ctx.data_mut(|d| {
                d.remove::<((u64, u64, u8, Subsampling), [egui::TextureHandle; 2])>(preview_id)
            });
        }
        match answer {
            Some(Answer::Ok) => self.export_jpeg(quality, sampling),
            Some(_) => {}
            None => self.jpeg_export = Some((quality, sampling)),
        }
    }
}
