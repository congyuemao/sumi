//! Layer moves and transforms.

use super::*;
use crate::i18n::tr;

impl App {
    // ---- moving and transforming ----

    /// Why the active layer cannot be moved, or `None` if it can.
    pub(super) fn movable(&self) -> Option<&'static str> {
        match self.doc.editor.document().layer(self.doc.active_layer) {
            Err(_) => Some(tr("⚠ 没有当前图层")),
            Ok(l) if l.is_folder() => Some(tr("⚠ 文件夹不能直接移动或变换，请选择其中的图层")),
            Ok(l) if l.foreign.is_some() => Some(tr("⚠ 此图层含未解析的数据，无法移动或变换")),
            Ok(_) => self.adjustment_problem(self.doc.active_layer, true, false),
        }
    }

    /// Like [`Self::movable`] for flipping and rotating the layer, which SAI
    /// puts under the painting lock instead of the moving lock.
    pub(super) fn flippable(&self) -> Option<&'static str> {
        match self.movable() {
            // only a lock or hidden-layer objection depends on the kind of edit
            Some(_)
                if self
                    .adjustment_problem(self.doc.active_layer, true, false)
                    .is_some() =>
            {
                self.adjustment_problem(self.doc.active_layer, false, false)
            }
            None => self.adjustment_problem(self.doc.active_layer, false, false),
            other => other,
        }
    }

    /// A pick needs a visible pixel. Plain movement uses the active layer.
    pub(super) fn move_target(
        doc: &Document,
        at: Pos2,
        active: LayerId,
        pick: bool,
    ) -> Option<LayerId> {
        if !pick {
            return Some(active);
        }
        let (x, y) = (at.x.floor() as i32, at.y.floor() as i32);
        if x < 0 || y < 0 || x >= doc.width as i32 || y >= doc.height as i32 {
            return None;
        }
        fn hit(
            doc: &sumi_core::Document,
            layers: &[sumi_core::Layer],
            x: i32,
            y: i32,
        ) -> Option<LayerId> {
            let mut best = None;
            // a clipping layer with nothing below it is drawn normally
            let mut base = true;
            for layer in layers {
                let visible = layer.props.visible && layer.props.opacity > 0.0;
                let here = if !visible {
                    None
                } else if layer.is_folder() {
                    layer
                        .active_mask()
                        .is_none_or(|m| m.value(x, y) < 1.0)
                        .then(|| hit(doc, layer.children(), x, y))
                        .flatten()
                } else {
                    doc.raster_covers(layer, x, y).then_some(layer.id)
                };
                if !layer.props.clipping {
                    // nothing clips to a pass-through folder: what is above
                    // it shows with or without paint in the folder
                    base = here.is_some() || !layer.takes_clips();
                }
                if base && here.is_some() {
                    best = here;
                }
            }
            best
        }
        hit(doc, &doc.layers, x, y)
    }

    pub(super) fn begin_move(&mut self, at: Pos2, pick: bool) {
        let Some(target) =
            Self::move_target(self.doc.editor.document(), at, self.doc.active_layer, pick)
        else {
            return;
        };
        if pick {
            self.set_active(target, false);
        }
        // Taking a selected part away changes the layer's pixels.
        let cuts = self.has_selection()
            && (self.doc.editor.document().layer(self.doc.active_layer))
                .is_ok_and(|l| l.is_raster());
        let problem = self.movable().or_else(|| {
            cuts.then(|| self.adjustment_problem(self.doc.active_layer, false, false))
                .flatten()
        });
        if let Some(why) = problem {
            self.status = why.into();
            return;
        }
        self.move_started = false;
        self.move_threshold = if pick {
            self.ui_cfg.pick_distance
        } else {
            self.ui_cfg.move_distance
        }
        .into();
        self.doc.drag = Some(Drag::Move(MoveDrag::new(self.doc.active_layer, at)));
    }

    pub(super) fn finish_move(&mut self) {
        let Some(d) = self.doc.drag.take_move_drag() else {
            return;
        };
        if let Some(p) = &d.preview {
            self.doc.stale_tiles.extend(p.touched.iter().copied());
        }
        if let Some(cmd) = d.command() {
            self.apply(cmd);
        }
    }

    /// Ctrl+T: put a transform frame around the selection (or the whole
    /// layer's painted area); with a frame already up, apply it.
    pub fn toggle_transform(&mut self) {
        if self.doc.transform.is_some() {
            self.finish_transform(true);
        } else {
            self.begin_transform(XformKind::Free);
        }
    }

    pub fn begin_transform(&mut self, kind: XformKind) {
        if self.busy() {
            return;
        }
        if self.doc.transform.is_some() {
            self.finish_transform(true);
        }
        // A transform moves the layer and draws its pixels anew: both locks
        // have to be open. Say so before the frame opens.
        let problem = self
            .movable()
            .or_else(|| self.adjustment_problem(self.doc.active_layer, false, false));
        if let Some(why) = problem {
            self.status = why.into();
            return;
        }
        let doc = self.doc.editor.document();
        let vector = self.pen_layer();
        let nodes = self.selected_pen_nodes();
        let bounds = if let Some(lines) = &vector {
            if !kind.is_affine() {
                self.status = tr("钢笔和形状图层可使用自由变换来平移、缩放和旋转").into();
                return;
            }
            match lines.frame_bounds(&nodes) {
                Ok(bounds) => bounds,
                Err(_) => {
                    self.status = tr("所选控制点已失效，请重新选择").into();
                    return;
                }
            }
        } else {
            let Ok(layer) = doc.raster(self.doc.active_layer) else {
                return;
            };
            doc.selection_bounds()
                .or_else(|| sumi_core::selection::content_bounds(&layer.tiles))
        };
        let Some(b) = bounds else {
            self.status = tr("⚠ 图层上没有可变换的内容").into();
            return;
        };
        let mut t = Transform::new(self.doc.active_layer, b);
        t.nodes = nodes;
        t.perspective = f64::from(self.perspective / 100.0);
        match kind {
            XformKind::Free | XformKind::Scale | XformKind::Rotate => t.box_mode = kind,
            XformKind::Deform => t.make_deform(),
            XformKind::Grid => t.set_grid(self.grid_size.0, self.grid_size.1, self.grid_kind),
        }
        self.doc.transform = Some(t);
        self.status = if kind == XformKind::Scale {
            tr("拖动边或角缩放，Shift 保持比例。Enter 应用，Esc 取消")
        } else if kind == XformKind::Rotate {
            tr("拖动边、角或框外区域旋转。Enter 应用，Esc 取消")
        } else if vector.is_some() {
            tr("拖动手柄缩放（Shift 保持比例），框外旋转，框内移动。Enter 应用，Esc 取消")
        } else {
            tr("变换：拖动手柄缩放（Shift 保持比例），框外拖动旋转，框内拖动移动，Ctrl+角点自由变形；Enter／双击应用，Esc 取消")
        }.into();
    }

    /// Switch the frame of the transform in progress to another mode. A
    /// changed frame is applied first when the new mode cannot continue it.
    pub fn set_transform_kind(&mut self, kind: XformKind) {
        if self.pen_layer().is_some() && !kind.is_affine() {
            self.status = tr("钢笔和形状图层可使用自由变换来平移、缩放和旋转").into();
            return;
        }
        let Some(t) = self.doc.transform.as_mut() else {
            self.begin_transform(kind);
            return;
        };
        if t.kind() == kind {
            return;
        }
        match (t.kind(), kind) {
            (a, XformKind::Free | XformKind::Scale | XformKind::Rotate) if a.is_affine() => {
                t.box_mode = kind;
                self.status = match kind {
                    XformKind::Scale => tr("缩放：Enter 应用，Esc 取消"),
                    XformKind::Rotate => tr("旋转：Enter 应用，Esc 取消"),
                    _ => tr("自由变换：Enter 应用，Esc 取消"),
                }
                .into();
            }
            (a, XformKind::Deform) if a.is_affine() => {
                t.make_deform();
                t.dirty = true;
            }
            _ if t.untouched() => match kind {
                XformKind::Grid => {
                    t.set_grid(self.grid_size.0, self.grid_size.1, self.grid_kind);
                }
                XformKind::Free | XformKind::Scale | XformKind::Rotate => {
                    t.make_box();
                    t.box_mode = kind;
                    t.grid = None;
                    t.dirty = true;
                }
                XformKind::Deform => {
                    t.grid = None;
                    t.make_deform();
                    t.dirty = true;
                }
            },
            _ => {
                // continue on the result of the current frame
                self.finish_transform(true);
                self.begin_transform(kind);
            }
        }
    }

    /// Apply (one command, with the chosen resampling) or cancel the
    /// transform in progress.
    pub fn finish_transform(&mut self, apply: bool) {
        if let Some(t) = self.doc.take_transform() {
            self.end_transform(&t, apply, None);
        }
    }

    /// Apply or cancel a transform taken from the active document (`parked`
    /// `None`) or from the parked document slot `parked`.
    pub(super) fn end_transform(&mut self, t: &Transform, apply: bool, parked: Option<usize>) {
        if !apply {
            self.status = tr("变换已取消").into();
            return;
        }
        match t.command(self.resample, self.tool_gestures.keep_line_width) {
            Some(cmd) => {
                if self.apply_to(parked, cmd).is_some() {
                    self.status = tr("变换已应用").into();
                }
            }
            None => self.status = tr("变换未改变图层").into(),
        }
    }
}
