//! Brush strokes, pressure and pen-tail handling.

use super::active_tool::TailStep;
use super::*;
use crate::i18n::tr;
use sumi_core::stabilizer::Ver1Input;

/// Inverse of View's horizontal mirror followed by clockwise rotation.
fn canvas_tip_angle(view: View, screen: f32) -> f32 {
    let angle = screen - view.angle.to_degrees();
    (if view.mirror { 180.0 - angle } else { angle }) % 360.0
}

/// The farthest a stroke point may lie from the canvas origin, in canvas
/// pixels. The largest canvas is 100000 pixels wide. A mouse on a 4K screen
/// gets this far only at the smallest zoom, where the stroke outside the
/// canvas is not visible.
const FARTHEST: f32 = 300_000.0;

/// A pen position that can be drawn to; `None` for one that is no number.
/// The path between two samples is walked dab by dab with `f32` sums: a
/// driver's nonsense coordinate millions of pixels away would take minutes,
/// and past about 2^20 pixels a small brush's step no longer changes the sum
/// at all, so the walk would never end.
fn drawable(c: Pos2) -> Option<Pos2> {
    (c.x.is_finite() && c.y.is_finite()).then(|| {
        c.clamp(
            Pos2::new(-FARTHEST, -FARTHEST),
            Pos2::new(FARTHEST, FARTHEST),
        )
    })
}

/// Hover history belongs to one surface, tool and input device. Keep the
/// ring across pen lifts, including after a normally completed taper.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Ver1Key {
    view: usize,
    viewport: egui::ViewportId,
    tool: ToolKind,
    selection_pen: Option<bool>,
    line_tool: Option<pen::PenTool>,
    canvas_tool: Option<CanvasTool>,
    uid: Option<u64>,
    level: Level,
    pen: bool,
}

#[derive(Default)]
pub(super) struct Ver1Stream {
    key: Option<Ver1Key>,
    pub(super) filter: Option<Ver1Input>,
    pub(super) tail: bool,
    pub(super) native_stroke: bool,
    pub(super) touch_fallback: bool,
    pub(super) wintab: bool,
}

impl Ver1Stream {
    pub(super) fn configure(&mut self, key: Option<Ver1Key>) {
        if self.key != key {
            self.filter = key.and_then(|k| Ver1Input::new(k.level, k.pen));
            self.key = key;
            self.tail = false;
        }
    }

    pub(super) fn release(&mut self) -> bool {
        self.tail = self
            .filter
            .as_mut()
            .is_some_and(|f| f.drawing() && !f.release());
        self.tail
    }

    pub(super) fn press(&mut self, point: StrokePoint, native: bool) -> StrokePoint {
        self.native_stroke = native;
        let Some(f) = &mut self.filter else {
            return point;
        };
        if self.key.is_some_and(|key| key.pen) {
            f.packet(point);
        }
        f.press(point)
    }

    pub(super) fn finish(&mut self) {
        if let Some(f) = &mut self.filter
            && f.drawing()
        {
            f.reset();
        }
        self.tail = false;
        self.native_stroke = false;
        self.touch_fallback = false;
    }
}

impl App {
    pub(super) fn ver1_key(
        &self,
        viewport: egui::ViewportId,
        pen: bool,
        enabled: bool,
    ) -> Option<Ver1Key> {
        enabled.then(|| Ver1Key {
            view: self.active,
            viewport,
            tool: self.tool.brush(),
            selection_pen: self.tool.selection_pen(),
            line_tool: self.pen_active().then_some(self.pen.tool),
            canvas_tool: self.tool.canvas(),
            uid: self.active_uid(),
            level: self.effective_stabilizer(),
            pen,
        })
    }

    pub(super) fn canvas_point(&self, area: Rect, at: Pos2, pressure: f32) -> StrokePoint {
        let c = drawable(self.view.to_canvas(area, at)).unwrap_or_else(|| {
            // Keep the pen where it was: the smoothing averages its samples,
            // and one that is no number would spoil the rest of the stroke.
            let last = self.doc.drag.stroke().and_then(|s| s.last_raw);
            last.map_or(Pos2::ZERO, |p| Pos2::new(p.x, p.y))
        });
        let screen = self.pen_packet.and_then(|p| p.tip_angle).unwrap_or(0.0);
        StrokePoint {
            x: c.x,
            y: c.y,
            pressure,
            tip_angle: Some(canvas_tip_angle(self.view, screen)),
        }
    }

    pub(super) fn canvas_hover(&mut self, viewport: egui::ViewportId, area: Rect, at: Pos2) {
        if self.doc.drag.stroke().is_none() {
            let key = self.ver1_key(viewport, true, self.ver1_stabilizer_enabled());
            self.ver1_input.configure(key);
            let point = self.canvas_point(area, at, 0.0);
            if let Some(f) = &mut self.ver1_input.filter {
                f.packet(point);
            }
        }
    }
    pub(super) fn pressure(&self) -> f32 {
        self.pressure_from(self.doc.pen_force)
    }

    pub(super) fn pressure_from(&self, force: Option<f32>) -> f32 {
        let raw = force.unwrap_or(1.0);
        // 绘制的最小笔压: below it nothing, above it the full range
        let min = self.ui_cfg.min_pressure.clamp(0.0, 0.9);
        if min > 0.0 && force.is_some() {
            ((raw - min) / (1.0 - min)).clamp(0.0, 1.0)
        } else {
            raw
        }
    }

    /// The pen's eraser end picks the eraser; the tip brings the previous
    /// tool back (as SAI does with the pen tail).
    pub(super) fn follow_pen_end(&mut self) {
        // only pen presses (the mouse leaves the tool alone)
        if !self.ui_cfg.pen_tail_eraser || self.doc.pen_force.is_none() {
            return;
        }
        let tail = if let Some(packet) = self.pen_packet {
            packet.eraser
        } else if self.tablet.active() && self.doc.canvas_gesture == Some(egui::ViewportId::ROOT) {
            self.tablet.eraser()
        } else {
            crate::ui::pen::eraser_end()
        };
        match self.tail.press(tail) {
            // A shape layer has nothing to erase with: both ends draw.
            TailStep::Erase if self.shape_layer() => {}
            TailStep::Erase => {
                let choice = self.tail_choice();
                self.leave_tool();
                if self.pen_layer().is_some() {
                    // Whatever was in hand (the hand tool, a custom pen) has
                    // to go: otherwise the eraser end would draw a line, or
                    // erase with that pen's thin tip.
                    self.tool.pick_path_tool();
                    self.pen.tool = super::pen::PenTool::Eraser;
                } else {
                    self.tool.pick_brush(ToolKind::Eraser);
                }
                // last: leaving a tool forgets what was put aside
                self.tail.hold(choice);
            }
            TailStep::Restore(choice) => self.restore_tail_choice(choice),
            TailStep::Keep => {}
        }
    }

    /// Whether a brush may paint on the active layer (`target`); sets the
    /// status message when not.
    pub(super) fn can_paint(&mut self, target: Target) -> bool {
        // the selection pen paints the selection, whatever the layer
        if target == Target::Selection {
            return true;
        }
        let doc = self.doc.editor.document();
        let Ok(layer) = doc.layer(self.doc.active_layer) else {
            return false;
        };
        let why = if layer.is_folder() && target == Target::Pixels {
            Some(tr("⚠ 当前选中的是文件夹，无法直接在其上绘画"))
        } else if layer.symm.is_some() {
            Some(tr("⚠ 无法在对称尺上绘画，请选择普通或钢笔图层"))
        } else if layer.pers.is_some() {
            Some(tr("⚠ 无法在透视尺上绘画，请选择普通或钢笔图层"))
        } else if layer.grid.is_some() {
            Some(tr("⚠ 无法在透视网格上绘画，请选择普通或钢笔图层"))
        } else if layer.foreign.is_some() {
            Some(tr(
                "⚠ sumi 尚无法编辑钢笔、形状、文字和尺子图层（将原样保存）",
            ))
        } else if !layer.props.visible {
            Some(tr("⚠ 当前图层已隐藏，无法在其上绘画"))
        } else if target == Target::Pixels && (layer.props.locks.paint || layer.props.locks.all) {
            Some(tr("⚠ 当前图层已锁定，无法在其上绘画"))
        } else if target == Target::Pixels {
            // the folders around it, and the base of its clipping group
            self.doc
                .layer_edit_problem(self.doc.active_layer, false, false, false)
        } else {
            // the locks protect the layer's pixels, not its mask
            (!self.doc.layer_shown(self.doc.active_layer)).then(|| tr("⚠ 图层或其父文件夹已隐藏"))
        };
        if let Some(w) = why {
            self.status = w.into();
        }
        why.is_none()
    }

    pub(super) fn begin_stroke(&mut self, area: Rect, pos: Pos2) -> bool {
        let target = self.edit_target();
        if !self.can_paint(target) {
            return false;
        }
        let doc = self.doc.editor.document();
        // the document's selection limits the preview exactly like the
        // commit, and a mask stroke previews on the mask
        let builder = match StrokeBuilder::for_target(self.stroke_brush(), doc, target) {
            Ok(b) => b.with_symmetry(self.stroke_symmetry()),
            Err(e) => {
                self.status = format!("⚠ {}", crate::i18n::error_text(&e));
                return false;
            }
        };
        self.note_color_used();
        self.doc.drag = Some(Drag::Stroke(ActiveStroke {
            layer: self.doc.active_layer,
            builder,
            stabilizer: StrokeInput::new(
                self.effective_stabilizer(),
                self.brush().details.curve_interpolation,
            ),
            target,
            symmetry: self.stroke_symmetry(),
            last_raw: None,
            points: Vec::new(),
            pen: false,
            straight: self.shortcut_line_mode(),
            start: self.doc.editor.stroke_start(),
        }));
        self.extend_stroke(area, pos)
    }

    pub(super) fn extend_stroke(&mut self, area: Rect, pos: Pos2) -> bool {
        let raw = self.canvas_point(area, pos, self.pressure());
        let Some(stroke) = self.doc.drag.stroke() else {
            return false;
        };
        let first = stroke.last_raw.is_none();
        let straight = stroke.straight;
        if first {
            let viewport = self.doc.canvas_gesture.unwrap_or(egui::ViewportId::ROOT);
            self.ver1_input.touch_fallback =
                self.doc.pen_force.is_some() && self.pen_packet.is_none();
            let key = self.ver1_key(
                viewport,
                self.pen_packet.is_some(),
                !straight && self.ver1_stabilizer_enabled(),
            );
            self.ver1_input.configure(key);
            self.ver1_input.native_stroke = self.pen_packet.is_some();
            self.ver1_input.wintab = viewport == egui::ViewportId::ROOT && self.tablet.active();
            if self.ver1_input.filter.is_some() {
                let curve = self.brush().details.curve_interpolation;
                self.doc.drag.stroke_mut().unwrap().stabilizer =
                    StrokeInput::new(Level::Plain(1), curve);
            }
        }
        if straight {
            return self.extend_straight_stroke(raw);
        }
        if self.ver1_input.filter.is_none()
            && self
                .doc
                .drag
                .stroke()
                .is_some_and(|s| s.last_raw == Some(raw))
        {
            return false;
        }
        // Ver.1 averages in the same coordinate space as its hover history.
        // Apply the ruler to that input sample before the stroke's curve.
        let mut input = raw;
        let mut ended = false;
        if first {
            input = self.ver1_input.press(raw, self.pen_packet.is_some());
        } else if let Some(f) = &mut self.ver1_input.filter {
            let result = f.packet(raw);
            let Some(point) = result.point else {
                return false;
            };
            input = point;
            ended = result.ended;
        }
        let snapped = self.snap_to_ruler(input, first);
        let Some(s) = self.doc.drag.stroke_mut() else {
            return false;
        };
        let Ok(layer) = self.doc.editor.document().layer(s.layer) else {
            return false;
        };
        s.last_raw = Some(raw);
        let mut changed = false;
        for point in s.stabilizer.push(snapped) {
            changed |= s.add(layer, point);
        }
        if ended {
            self.finish_stroke();
            self.doc.canvas_gesture = None;
        }
        changed
    }

    pub(super) fn refresh_stroke_tiles(&mut self, ctx: &egui::Context) {
        let Some(s) = self.doc.drag.stroke_mut() else {
            return;
        };
        let mut dirty = s.builder.take_dirty();
        if s.straight {
            let replaced = std::mem::take(&mut self.doc.stale_tiles);
            // The GPU display also holds CPU stroke previews. Tiles no longer
            // touched by the new endpoint must return to the document pixels.
            self.gpu_display.invalidate(&Dirty::Tiles(replaced.clone()));
            dirty.extend(replaced);
        }
        if s.target == Target::Selection {
            // shown as an outline over the canvas, not on the layer
            return;
        }
        let preview = s.builder.preview(s.layer);
        let state = self.doc.editor.state_id();
        self.doc
            .tiles
            .refresh_stroke(ctx, self.doc.editor.document(), state, dirty, &preview);
    }

    pub(super) fn finish_stroke(&mut self) {
        self.ver1_input.finish();
        self.doc.tiles.end_stroke();
        let Some(mut s) = self.doc.drag.take_stroke() else {
            return;
        };
        // Let the stabilized line catch up with where the pen lifted.
        if !s.straight
            && let Ok(layer) = self.doc.editor.document().layer(s.layer)
        {
            for p in s.stabilizer.finish() {
                s.add(layer, p);
            }
        }
        if s.points.is_empty() {
            return;
        }
        if s.pen {
            self.finish_pen_stroke(s.layer, s.points, s.symmetry);
            return;
        }
        let brush = s.builder.brush().clone();
        if let Some(last) = s.points.last() {
            self.doc.last_stroke_end = Some((s.layer, *last));
        }
        // The stroke is committed as a normal, replayable command. Replaying
        // its points gives exactly the previewed pixels (plus the last batch
        // a mixing tool holds back until the pen lifts), so the live builder
        // finishes them instead of painting the whole stroke again; the core
        // falls back to replaying when anything changed since the stroke
        // began.
        let cmd = Command::Stroke {
            layer: s.layer,
            brush,
            points: s.points,
            target: s.target,
            symmetry: s.symmetry,
        };
        let prepared = self
            .doc
            .editor
            .prepare_live_stroke(&cmd, s.start, s.builder)
            .map(Into::into);
        self.apply_with(cmd, None, prepared);
    }

    fn extend_straight_stroke(&mut self, raw: StrokePoint) -> bool {
        let Some(s) = self.doc.drag.stroke_mut() else {
            return false;
        };
        if s.last_raw == Some(raw) {
            return false;
        }
        let doc = self.doc.editor.document();
        let Ok(layer) = doc.layer(s.layer) else {
            return false;
        };
        // The previous endpoint may have touched tiles the replacement no
        // longer reaches. Refresh both sets so no old segment survives.
        let preview = s.builder.preview(s.layer);
        self.doc.stale_tiles.extend(preview.tiles.keys().copied());
        self.doc.stale_tiles.extend(preview.mask.keys().copied());
        let Ok(builder) = StrokeBuilder::for_target(s.builder.brush().clone(), doc, s.target)
        else {
            return false;
        };
        let start = s.points.first().copied().unwrap_or(raw);
        s.builder = builder.with_symmetry(s.symmetry);
        s.points.clear();
        s.last_raw = Some(raw);
        s.add(layer, start);
        s.add(layer, raw);
        true
    }
}

#[cfg(test)]
mod angle_tests {
    use super::*;

    /// A stroke to where a broken driver says the pen is must end. (Before
    /// `drawable` the walk to 1e9 did not: run it on a thread and see.) A
    /// point still too far away for the brush is refused, and
    /// `ActiveStroke::add` then leaves it out of the stroke.
    #[test]
    fn nonsense_pen_positions_can_be_drawn_to() {
        assert_eq!(drawable(pos2(f32::NAN, 1.0)), None);
        assert_eq!(drawable(pos2(1.0, f32::INFINITY)), None);
        assert_eq!(drawable(pos2(-7.5, 90_000.25)), Some(pos2(-7.5, 90_000.25)));
        let doc = Document::new(64, 64, None).unwrap();
        let mut brush = ToolKind::Pencil.preset();
        brush.size = 1.0;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut builder = StrokeBuilder::new(brush, 64, 64).unwrap();
            for at in [pos2(5.0, 5.0), pos2(1e9, -1e30), pos2(-1e12, 6.0)] {
                let at = drawable(at).unwrap();
                let _ = builder.push(
                    &doc.layers[0],
                    StrokePoint {
                        x: at.x,
                        y: at.y,
                        pressure: 1.0,
                        tip_angle: None,
                    },
                );
            }
            let _ = tx.send(builder.tiles().len());
        });
        let tiles = rx.recv_timeout(Duration::from_secs(60)).expect("it ends");
        assert_eq!(tiles, 1);
    }

    use egui::{pos2, vec2};

    #[test]
    fn pen_direction_inverts_view_rotation_then_mirror() {
        assert_eq!(canvas_tip_angle(View::default(), -180.), -180.);
        let area = Rect::from_min_size(pos2(4., 11.), vec2(300., 200.));
        for mirror in [false, true] {
            for rotation in [-135.0_f32, 0., 70., 180.] {
                let view = View {
                    angle: rotation.to_radians(),
                    mirror,
                    zoom: 2.5,
                    offset: vec2(10., 20.),
                };
                for angle in [0.0_f32, 42., 90., 179., 279., 359.] {
                    let start = pos2(10., 20.);
                    let (s, c) = angle.to_radians().sin_cos();
                    let v = view.to_screen(area, start + vec2(c, s) * 40.)
                        - view.to_screen(area, start);
                    let actual = canvas_tip_angle(view, v.y.atan2(v.x).to_degrees());
                    assert!(((actual - angle + 180.).rem_euclid(360.) - 180.).abs() < 0.001);
                }
            }
        }
    }
}
