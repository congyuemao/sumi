use eframe::egui::{Pos2, Rect};
use sumi_core::linework;
use sumi_core::stabilizer::StrokeInput;
use sumi_core::symmetry::Symmetry;
use sumi_core::{BrushParams, Command, LayerId, StrokeBuilder, StrokePoint, Target};

use super::{App, Drag, PenMode, PenTool, REACH, hardness_step};
use crate::app::ActiveStroke;

impl App {
    pub(in crate::app) fn pen_stroke_brush(&self) -> BrushParams {
        let style = self.pen_style();
        let paper = self
            .doc
            .editor
            .document()
            .layer(self.doc.active_layer)
            .ok()
            .and_then(|l| l.props.paper.clone());
        BrushParams {
            min_size: style.min_size,
            size_by_pressure: true,
            min_density: style.min_density,
            density_by_pressure: style.min_density < 1.0,
            ..linework::line_brush(&style.ink(), paper.as_ref())
        }
    }

    pub(super) fn begin_pen_stroke(&mut self, area: Rect, pos: Pos2) -> bool {
        if !self.can_paint(Target::Pixels) {
            return false;
        }
        let brush = self.pen_stroke_brush();
        let doc = self.doc.editor.document();
        let builder = match StrokeBuilder::new(brush, doc.width, doc.height) {
            Ok(b) => b.linework().with_symmetry(self.stroke_symmetry()),
            Err(e) => {
                self.status = format!("⚠ {}", crate::i18n::error_text(&e));
                return false;
            }
        };
        self.note_color_used();
        self.doc.drag = Some(crate::app::drag::Drag::Stroke(ActiveStroke {
            layer: self.doc.active_layer,
            builder,
            stabilizer: StrokeInput::new(
                self.effective_stabilizer(),
                self.brush().details.curve_interpolation,
            ),
            target: Target::Pixels,
            symmetry: self.stroke_symmetry(),
            last_raw: None,
            points: Vec::new(),
            pen: true,
            straight: false,
            start: self.doc.editor.stroke_start(),
        }));
        self.extend_stroke(area, pos)
    }

    /// The pen stroke ends: it becomes a line.
    pub(in crate::app) fn finish_pen_stroke(
        &mut self,
        layer: LayerId,
        mut points: Vec<StrokePoint>,
        symmetry: Option<Symmetry>,
    ) {
        let style = self.pen_style();
        // 画面上的容差: the tolerance in screen pixels
        let tolerance = if self.pen.tolerance_screen {
            self.pen.tolerance / self.view.zoom.max(1e-3)
        } else {
            self.pen.tolerance
        }
        .clamp(0.1, 100.0);
        if self.pen.trim_hooks {
            let screen_px = self.pen_brush().details.anti_hook.unwrap_or(6);
            linework::vectorize::trim_pen_hooks(
                &mut points,
                f64::from(screen_px) / f64::from(self.view.zoom.max(1e-3)),
            );
        }
        self.apply(Command::PenStroke {
            symmetry,
            layer,
            points,
            style,
            tolerance,
            pressure_points: self.pen.pressure_points,
            curve: self.pen_curve(),
            trim_hooks: false,
        });
    }

    /// 修正液 / 修改线 / 改颜色 at a canvas point.
    pub(super) fn pen_touch(&mut self, c: Pos2) {
        let Some(Drag::Touch {
            layer,
            last,
            done,
            key,
        }) = &mut self.pen.gestures.drag
        else {
            return;
        };
        let (layer, key, from) = (*layer, *key, *last);
        *last = c;
        let done_before = done.clone();
        let Some(w) = self
            .doc
            .editor
            .document()
            .layer(layer)
            .ok()
            .and_then(|l| l.linework.clone())
        else {
            return;
        };
        let tool = self.pen.tool;
        if tool == PenTool::Eraser {
            // 修正液: cut along the eraser's way, on the target layers
            let radius = f64::from(self.pen_brush().size / 2.0);
            let points = vec![
                [f64::from(from.x), f64::from(from.y)],
                [f64::from(c.x), f64::from(c.y)],
            ];
            let extent = self.pen.erase_extent;
            let mut layers: Vec<_> = self.doc.multi.iter().copied().collect();
            layers.sort_unstable();
            self.apply_merging(
                Command::ErasePenLayers {
                    layer,
                    points,
                    radius,
                    extent,
                    scopes: linework::PenEraseScopes {
                        scope: self.pen.erase_target,
                        intersection_source: self.pen.intersection_source,
                        layers,
                    },
                },
                key,
            );
            return;
        }
        let reach = f64::from(REACH / self.view.zoom);
        // along the pointer's way, every 2 px
        let d = (c - from).length();
        let steps = (d / 2.0).ceil().max(1.0) as usize;
        let mut hits = Vec::new();
        for k in 0..=steps {
            let p = from + (c - from) * (k as f32 / steps as f32);
            if let Some(id) = w.hit_path([f64::from(p.x), f64::from(p.y)], reach)
                && !done_before.contains(&id)
                && !hits.contains(&id)
            {
                hits.push(id);
            }
        }
        if hits.is_empty() {
            return;
        }
        if let Some(Drag::Touch { done, .. }) = &mut self.pen.gestures.drag {
            done.extend(&hits);
        }
        let cmd = match tool {
            PenTool::Weight => {
                // 修改线: the tool's width, density, hardness (and the
                // group's binary look)
                let b = self.pen_brush();
                Command::SetPenStyle {
                    layer,
                    paths: hits,
                    color: None,
                    size: Some(b.size.clamp(0.1, 1000.0)),
                    density: Some(b.density),
                    hardness: Some(hardness_step(b)),
                    binary: Some(self.pen.mode == PenMode::Binary),
                }
            }
            _ => Command::SetPenStyle {
                layer,
                paths: hits,
                color: Some(self.color),
                size: None,
                density: None,
                hardness: None,
                binary: None,
            },
        };
        self.apply_merging(cmd, key);
    }
}
