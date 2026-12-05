//! Cached, pressure-varying sample rendered by the canvas stroke engine.
use crate::app::App;
use crate::ui::paint;
use eframe::egui::{self, Color32, Rect, pos2};
use sumi_core::{BrushParams, Document, StrokeBuilder, StrokePoint, ToolKind, layer::PaperTexture};

#[derive(PartialEq)]
struct Sample {
    brush: BrushParams,
    linework: bool,
    paper: Option<PaperTexture>,
    assets_generation: u64,
    size: [usize; 2],
    selection_pen: Option<bool>,
}

pub(super) struct Preview {
    sample: Sample,
    texture: egui::TextureHandle,
}

impl Sample {
    fn render(&self) -> sumi_core::Result<egui::ColorImage> {
        let [w, h] = self.size;
        let mut doc = Document::new(w as u32, h as u32, None)?;
        let layer = &mut doc.layers[0];
        let mut b = self.brush.clone();
        if self.selection_pen.is_some() {
            b.color = sumi_core::Color([128, 128, 255]);
        }
        let erase = b.erases() || self.selection_pen == Some(true);
        if self.selection_pen == Some(true) {
            b.tool = if b.tool.binary() {
                ToolKind::BinaryEraser
            } else {
                ToolKind::Eraser
            };
        }
        let mixed = b.tool.mixes() || matches!(b.tool, ToolKind::Blur | ToolKind::Smudge);
        layer.props.paper.clone_from(&self.paper);
        for y in 0..h {
            for x in 0..w {
                let color = if erase {
                    if self.selection_pen.is_some() {
                        [0.5, 0.5, 1.0, 1.0]
                    } else {
                        [0.1, 0.1, 0.1, 1.0]
                    }
                } else if mixed && y >= h / 2 {
                    if x < w / 2 {
                        [0.22, 0.44, 0.85, 1.0]
                    } else {
                        [0.3, 0.76, 0.48, 1.0]
                    }
                } else {
                    continue;
                };
                layer.set_pixel(x as i32, y as i32, color);
            }
        }
        // Sumi fits the tip to the sample strip and retains its dynamics.
        b.size = b.size.min(h as f32 * 0.66);
        let mut stroke = StrokeBuilder::new(b, w as u32, h as u32)?;
        if self.linework {
            stroke = stroke.linework();
        }
        for i in 0..=40 {
            let t = i as f32 / 40.0;
            stroke.push(
                layer,
                StrokePoint {
                    x: (0.08 + 0.84 * t) * w as f32,
                    y: (0.5 + (t * std::f32::consts::TAU).sin() * 0.18) * h as f32,
                    pressure: 0.12 + 0.88 * (std::f32::consts::PI * t).sin(),
                    tip_angle: None,
                },
            )?;
        }
        stroke.finish(layer);
        layer.tiles.extend(stroke.into_tiles());
        layer.props.paper = None;
        Ok(egui::ColorImage::from_rgba_unmultiplied(
            self.size,
            &doc.render_rgba8(),
        ))
    }
}

impl App {
    pub(super) fn brush_preview(&mut self, p: &egui::Painter, rect: Rect) {
        paint::sai_box(p, rect, &paint::SUNKEN);
        let inner = rect.shrink(2.0);
        let linework = self.pen_active()
            && matches!(
                self.path_tool(),
                crate::app::pen::PenTool::Pen
                    | crate::app::pen::PenTool::Curve
                    | crate::app::pen::PenTool::Polyline
            );
        let sample = Sample {
            brush: if linework {
                self.pen_stroke_brush()
            } else {
                self.stroke_brush()
            },
            linework,
            assets_generation: sumi_core::texture::generation(),
            paper: self
                .doc
                .editor
                .document()
                .layer(self.doc.active_layer)
                .ok()
                .and_then(|l| l.props.paper.clone()),
            size: [
                (inner.width() / self.metrics.scale)
                    .round()
                    .clamp(1.0, 600.0) as usize,
                51,
            ],
            selection_pen: self.tool.selection_pen(),
        };
        if self
            .tool_ui
            .preview
            .as_ref()
            .is_none_or(|p| p.sample != sample)
        {
            self.tool_ui.preview = sample.render().ok().map(|image| Preview {
                sample,
                texture: p
                    .ctx()
                    .load_texture("brush-preview", image, egui::TextureOptions::LINEAR),
            });
        }
        let clip = p.with_clip_rect(inner);
        let cell = (16.0 * self.metrics.scale).round().max(1.0);
        for y in 0..(inner.height() / cell).ceil() as i32 {
            for x in 0..(inner.width() / cell).ceil() as i32 {
                paint::fill(
                    &clip,
                    paint::r(
                        inner.left() + x as f32 * cell,
                        inner.top() + y as f32 * cell,
                        cell,
                        cell,
                    ),
                    if (x + y) % 2 == 0 {
                        Color32::WHITE
                    } else {
                        Color32::from_gray(243)
                    },
                );
            }
        }
        if let Some(preview) = &self.tool_ui.preview {
            clip.image(
                preview.texture.id(),
                inner,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }

    pub(crate) fn preview_uses_binary_ink(&self) -> bool {
        self.tool_ui
            .preview
            .as_ref()
            .is_some_and(|p| p.sample.linework && p.sample.brush.tool == ToolKind::Binary)
    }

    pub(crate) fn preview_texture_id(&self) -> Option<egui::TextureId> {
        self.tool_ui.preview.as_ref().map(|p| p.texture.id())
    }
}
