//! Compare the same centered, MCU-aligned crop as the system-picker JPEG dialog.
use crate::i18n::tr;
use crate::ui::{dialog as dlg, theme::Metrics, widgets};
use eframe::egui::{self, Id, Rect, TextureHandle, pos2, vec2};
use sumi_core::{Color, Document};
use sumi_format::Subsampling;

pub(super) struct JpegPreview {
    textures: [TextureHandle; 2],
    original: bool,
}

impl JpegPreview {
    pub(super) fn new(
        ctx: &egui::Context,
        doc: &Document,
        quality: u8,
        sampling: Subsampling,
    ) -> Result<Self, String> {
        let (w, h) = (doc.width.min(384), doc.height.min(128));
        let (x, y) = ((doc.width - w) / 32 * 16, (doc.height - h) / 32 * 16);
        let mut pixels = doc.render_region_rgba8([x, y, x + w, y + h]);
        let bg = doc.background.unwrap_or(Color::WHITE);
        let bytes =
            sumi_format::encode_jpeg_pixels(&pixels, (w, h), bg, doc.resolution, quality, sampling)
                .map_err(|e| e.to_string())?;
        let (_, _, compressed) = sumi_core::io::decode_jpeg(&bytes).map_err(|e| e.to_string())?;
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let alpha = u32::from(pixel[3]);
            for (channel, background) in pixel[..3].iter_mut().zip(bg.0) {
                *channel =
                    ((u32::from(*channel) * alpha + u32::from(background) * (255 - alpha) + 127)
                        / 255) as u8;
            }
            pixel[3] = 255;
        }
        let textures = [pixels, compressed].map(|rgba| {
            ctx.load_texture(
                "viewer-jpeg-preview",
                egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba),
                egui::TextureOptions::NEAREST,
            )
        });
        Ok(Self {
            textures,
            original: false,
        })
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, m: &Metrics) -> bool {
        let size = (ctx.content_rect().size() / m.scale - vec2(10., 10.)).min(vec2(418., 242.));
        let col = 115.0 + dlg::label_room(ctx, &[tr("原始图像"), tr("JPEG 图像")], 87.0, m);
        dlg::show(
            ctx,
            "viewer-jpeg-preview",
            tr("JPEG 预览"),
            size,
            true,
            m,
            |ui, c| {
                for (i, text) in [tr("原始图像"), tr("JPEG 图像")].iter().enumerate() {
                    if widgets::check_box(
                        ui,
                        c.min + vec2(10. + col * i as f32, 16.) * m.scale,
                        text,
                        self.original == (i == 0),
                        true,
                        Id::unique(("viewer-preview-mode", i)),
                        m,
                    )
                    .0
                    .clicked()
                    {
                        self.original = i == 0;
                    }
                }
                let texture = &self.textures[usize::from(!self.original)];
                let size = texture.size_vec2();
                let scale = m.scale.min((c.width() - 16. * m.scale) / size.x);
                ui.painter().image(
                    texture.id(),
                    Rect::from_min_size(c.min + vec2(8., 43.) * m.scale, size * scale),
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    egui::Color32::WHITE,
                );
                dlg::footer(ui, c, m, &[(tr("返回"), true)]).map(|_| dlg::Answer::Ok)
            },
        )
        .is_some()
    }
}
