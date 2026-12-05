//! Selection commands and selection gestures.

use super::*;
use crate::i18n::tr;

impl App {
    // ---- selection ----

    pub fn has_selection(&self) -> bool {
        !self.doc.editor.document().selection().tiles.is_empty()
    }

    pub fn select_all(&mut self) {
        self.apply(Command::SelectAll);
    }

    pub fn deselect(&mut self) {
        if self.has_selection() {
            self.apply(Command::Deselect);
        }
    }

    pub fn invert_selection(&mut self) {
        self.apply(Command::InvertSelection);
    }

    pub fn grow_selection(&mut self, pixels: u32, grow: bool) {
        if grow {
            self.apply(Command::GrowSelection { pixels, grow });
        } else {
            // The one-pixel menu shortcut always ignores the canvas border.
            self.shrink_selection(pixels, false);
        }
    }

    pub(super) fn shrink_selection(&mut self, pixels: u32, canvas_border: bool) {
        self.apply(Command::ShrinkSelection {
            pixels,
            canvas_border,
        });
    }

    /// 羽化选区 (sumi's own): soften the selection's edge.
    pub fn feather_selection(&mut self, radius: u32) {
        self.apply(Command::FeatherSelection {
            radius: radius as f32,
        });
    }

    /// Select by the opacity of `layer` (SAI: Ctrl+click on the layer).
    pub fn select_from_layer(&mut self, layer: LayerId, combine: Combine) {
        if self.doc.editor.document().raster(layer).is_err() {
            self.status = tr("⚠ 文件夹不含自身的像素，请选择普通图层").into();
            return;
        }
        self.apply(Command::SelectFromLayerOpacity { layer, combine });
    }

    pub(super) fn wand_click(&mut self, at: Pos2, combine: Combine) {
        let doc = self.doc.editor.document();
        let source = if self.wand.marked {
            SampleSource::Marked
        } else if !self.wand.merged && doc.raster(self.doc.active_layer).is_ok() {
            SampleSource::Layer(self.doc.active_layer)
        } else {
            SampleSource::Flattened
        };
        let w = self.wand;
        self.apply(Command::SelectWand {
            x: f64::from(at.x),
            y: f64::from(at.y),
            source,
            mode: w.mode,
            tolerance: w.tolerance,
            gap: w.gap,
            expand: w.expand,
            omissions: w.omissions,
            antialias: w.antialias,
            ignore_selected: w.ignore_existing,
            combine,
        });
    }

    /// The rectangle / ellipse / lasso is done: turn it into one selection command.
    pub fn finish_selection(&mut self) {
        let Some(d) = self.doc.sel_drag.take() else {
            return;
        };
        match d.shape {
            SelShape::Rect | SelShape::Ellipse => match d.rect() {
                Some([x0, y0, x1, y1]) => {
                    let cmd = if d.shape == SelShape::Ellipse {
                        Command::SelectEllipse {
                            x0,
                            y0,
                            x1,
                            y1,
                            combine: d.combine,
                            antialias: true,
                        }
                    } else {
                        Command::SelectRect {
                            x0,
                            y0,
                            x1,
                            y1,
                            combine: d.combine,
                        }
                    };
                    self.apply(cmd);
                }
                // a click without a drag deselects (GrazySAI, SAI)
                None if d.combine == Combine::Replace => self.deselect(),
                None => {}
            },
            SelShape::Lasso => {
                let mut pts: Vec<[f64; 2]> = Vec::with_capacity(d.points.len());
                for p in &d.points {
                    let q = [f64::from(p.x), f64::from(p.y)];
                    if pts
                        .last()
                        .is_none_or(|l: &[f64; 2]| (l[0] - q[0]).hypot(l[1] - q[1]) >= 0.5)
                    {
                        pts.push(q);
                    }
                }
                if pts.len() >= 3 {
                    self.apply(Command::SelectPolygon {
                        points: pts,
                        combine: d.combine,
                        antialias: self.tool_gestures.lasso_aa,
                    });
                } else if d.combine == Combine::Replace {
                    self.deselect();
                }
            }
        }
    }
}
