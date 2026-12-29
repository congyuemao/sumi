//! A separate raster for trying brushes. No commands enter the open document.

use std::collections::VecDeque;
use std::path::Path;

use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions};
use sumi_core::stabilizer::{Level, StrokeInput};
use sumi_core::tile::{ONE, Tile};
use sumi_core::{BrushParams, Color, Document, Layer, StrokeBuilder, StrokePoint, ToolKind, io};

use super::strokes::Ver1Stream;
use super::{App, CanvasTool};
use crate::i18n::{tr, trf};
use crate::tablet::PenPhase;

const HISTORY: usize = 16;
// The stored load error is also returned verbatim to MCP clients.
const LOAD_ERROR_PREFIX: &str = "便签薄读取失败："; // i18n: keep
const SIZE_LIMIT_ERROR: &str = "便签薄宽高不能超过 4096 像素。"; // i18n: key

pub(super) type BookHistory = (VecDeque<Layer>, Vec<Layer>);

struct PadStroke {
    builder: StrokeBuilder,
    stabilizer: StrokeInput,
    last: Option<StrokePoint>,
}

pub(crate) struct ScratchPad {
    doc: Document,
    stroke: Option<PadStroke>,
    undo: VecDeque<Layer>,
    redo: Vec<Layer>,
    texture: Option<TextureHandle>,
    refresh: bool,
    dirty: bool,
    pub(super) load_error: Option<String>,
    /// Pressure for egui's pointer event paired with a Touch event. Native
    /// packet pressure belongs only to that packet.
    touch_force: Option<(Pos2, f32)>,
    input_source: Option<(egui::ViewportId, crate::ui::config::TabletApi)>,
    input: Ver1Stream,
    picking: Option<(egui::PointerButton, bool)>,
    /// The displayed interior, also used by the input self-test.
    pub area: Rect,
}

impl ScratchPad {
    pub(super) fn blank() -> Self {
        Self::from_document(Document::new(1, 1, Some(Color::WHITE)).expect("valid pad size"))
    }

    pub(crate) fn read(path: &Path, allow_missing: bool) -> Result<Self, String> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if allow_missing && e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::blank());
            }
            Err(e) => return Err(e.to_string()),
        };
        let (w, h, rgba) = io::decode_png(&bytes).map_err(|e| e.to_string())?;
        if w > 4096 || h > 4096 {
            return Err(SIZE_LIMIT_ERROR.into());
        }
        let mut doc = Document::new(w, h, Some(Color::WHITE)).map_err(|e| e.to_string())?;
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let a = f32::from(rgba[i + 3]) / 255.0;
                let c = |n| f32::from(rgba[i + n]) / 255.0 * a + 1.0 - a;
                doc.layers[0].set_pixel(x as i32, y as i32, [c(0), c(1), c(2), 1.0]);
            }
        }
        Ok(Self::from_document(doc))
    }

    pub(crate) fn load(path: &Path, allow_missing: bool) -> Self {
        Self::read(path, allow_missing).unwrap_or_else(|e| {
            let mut pad = Self::blank();
            pad.load_error = Some(format!("{LOAD_ERROR_PREFIX}{e}"));
            pad
        })
    }

    pub(super) fn read_error_text(error: &str) -> &str {
        if error == SIZE_LIMIT_ERROR {
            tr(SIZE_LIMIT_ERROR)
        } else {
            error
        }
    }

    pub(super) fn load_error_text(&self) -> Option<String> {
        let raw = self.load_error.as_deref()?;
        let detail = raw.strip_prefix(LOAD_ERROR_PREFIX).unwrap_or(raw);
        Some(trf(
            "便签薄读取失败：{error}",
            &[("error", &Self::read_error_text(detail))],
        ))
    }

    fn from_document(mut doc: Document) -> Self {
        white_paper(&mut doc);
        Self {
            doc,
            stroke: None,
            undo: VecDeque::new(),
            redo: Vec::new(),
            texture: None,
            refresh: true,
            dirty: false,
            load_error: None,
            touch_force: None,
            input_source: None,
            input: Default::default(),
            picking: None,
            area: Rect::NOTHING,
        }
    }

    pub(super) fn document(&self) -> &Document {
        &self.doc
    }

    pub(super) fn input_active(&self) -> bool {
        self.stroke.is_some() || self.picking.is_some()
    }

    pub(super) fn commit_mcp(&mut self, mut doc: Document) {
        self.remember();
        white_paper(&mut doc);
        self.doc = doc;
        self.changed();
    }

    pub fn size(&self) -> [u32; 2] {
        [self.doc.width, self.doc.height]
    }

    pub fn grow(&mut self, width: u32, height: u32) {
        let w = width.clamp(1, 4096).max(self.doc.width);
        let h = height.clamp(1, 4096).max(self.doc.height);
        if [w, h] != self.size() {
            self.finish();
            self.doc.width = w;
            self.doc.height = h;
            white_paper(&mut self.doc);
            self.changed();
        }
    }

    fn changed(&mut self) {
        self.refresh = true;
        self.dirty = true;
    }

    fn remember(&mut self) {
        self.undo.push_back(self.doc.layers[0].clone());
        if self.undo.len() > HISTORY {
            self.undo.pop_front();
        }
        self.redo.clear();
    }

    pub(super) fn take_history(&mut self) -> Option<BookHistory> {
        (self.can_undo() || self.can_redo()).then(|| {
            (
                std::mem::take(&mut self.undo),
                std::mem::take(&mut self.redo),
            )
        })
    }

    pub(super) fn set_history(&mut self, (undo, redo): BookHistory) {
        self.undo = undo;
        self.redo = redo;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        self.finish();
        if let Some(layer) = self.undo.pop_back() {
            self.redo
                .push(std::mem::replace(&mut self.doc.layers[0], layer));
            white_paper(&mut self.doc);
            self.changed();
        }
    }

    pub fn redo(&mut self) {
        self.finish();
        if let Some(layer) = self.redo.pop() {
            self.undo
                .push_back(std::mem::replace(&mut self.doc.layers[0], layer));
            white_paper(&mut self.doc);
            self.changed();
        }
    }

    pub fn clear(&mut self) {
        self.finish();
        self.remember();
        self.doc.layers[0].tiles.clear();
        white_paper(&mut self.doc);
        self.changed();
    }

    pub fn begin(&mut self, brush: BrushParams, size: [u32; 2], level: Level) {
        self.finish();
        let input = StrokeInput::new(level, brush.details.curve_interpolation);
        match StrokeBuilder::new(brush, size[0], size[1]) {
            Ok(builder) => {
                self.stroke = Some(PadStroke {
                    builder,
                    stabilizer: input,
                    last: None,
                });
            }
            Err(e) => eprintln!("sumi: cannot start scratch pad stroke: {e}"),
        }
    }

    pub fn extend(&mut self, point: StrokePoint) {
        if let Some(s) = &mut self.stroke
            && s.last != Some(point)
        {
            s.last = Some(point);
            for smoothed in s.stabilizer.push(point) {
                if s.builder.push(&self.doc.layers[0], smoothed).is_ok() {
                    self.refresh = true;
                }
            }
        }
    }

    pub fn finish(&mut self) {
        self.input.finish();
        let Some(mut s) = self.stroke.take() else {
            return;
        };
        for point in s.stabilizer.finish() {
            let _ = s.builder.push(&self.doc.layers[0], point);
        }
        // Mixing brushes hold their last batch until the pen lifts.
        s.builder.finish(&self.doc.layers[0]);
        let tiles = s.builder.into_tiles();
        if !tiles.is_empty() {
            self.remember();
            self.doc.layers[0].tiles.extend(tiles);
            white_paper(&mut self.doc);
            self.changed();
        }
    }

    pub fn pick(&self, at: Pos2) -> Option<Color> {
        // The pad has one opaque layer. Sampling it also keeps thumbnail
        // generation from compositing a whole tile for each sampled pixel.
        let p = self
            .doc
            .pick_color(
                at.x.floor() as i32,
                at.y.floor() as i32,
                Some(self.doc.layers[0].id),
            )
            .ok()??;
        let [r, g, b, _] = sumi_core::document::unpremultiply_u8(p);
        Some(Color([r, g, b]))
    }

    pub fn save(&mut self, path: &Path) -> sumi_core::Result<()> {
        self.finish();
        if self.dirty && self.load_error.is_none() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let tmp = path.with_extension("png.tmp");
            io::write_png(&self.doc, &tmp)?;
            std::fs::rename(tmp, path)?;
            self.dirty = false;
        }
        Ok(())
    }

    pub fn end_frame(&mut self, ctx: &egui::Context) {
        if !self.area.is_positive()
            || (!self.input.native_stroke
                && !self.input.tail
                && !ctx.input(|i| i.pointer.primary_down()))
        {
            self.finish();
        }
        if self
            .picking
            .is_some_and(|(b, native)| !native && !ctx.input(|i| i.pointer.button_down(b)))
        {
            self.picking = None;
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            self.touch_force = None;
        }
    }

    pub fn paint(&mut self, ui: &egui::Ui, scale: f32) {
        if self.refresh || self.texture.is_none() {
            let mut preview = self.doc.clone();
            if let Some(s) = &self.stroke {
                preview.layers[0]
                    .tiles
                    .extend(s.builder.tiles().iter().map(|(k, t)| (*k, t.clone())));
            }
            let image = ColorImage::from_rgba_unmultiplied(
                [preview.width as usize, preview.height as usize],
                &preview.render_rgba8(),
            );
            if let Some(texture) = &mut self.texture {
                texture.set(image, TextureOptions::NEAREST);
            } else {
                self.texture = Some(ui.ctx().load_texture(
                    "sumi-scratchpad",
                    image,
                    TextureOptions::NEAREST,
                ));
            }
            self.refresh = false;
        }
        if let Some(texture) = &self.texture {
            // Cropping keeps one raster pixel per logical pixel at 100%.
            let uv = Rect::from_min_max(
                Pos2::ZERO,
                egui::pos2(
                    self.area.width() / scale / self.doc.width as f32,
                    self.area.height() / scale / self.doc.height as f32,
                ),
            );
            ui.painter()
                .image(texture.id(), self.area, uv, Color32::WHITE);
        }
    }
}

fn pad_brush(
    settings: &BrushParams,
    color: Color,
    background: Color,
    size: f32,
    transparent: bool,
) -> BrushParams {
    let mut brush = App::brush_with_background(settings, background);
    brush.color = color;
    brush.size = size.clamp(1.0, 100.0);
    if transparent {
        brush.tool = ToolKind::Eraser;
    }
    brush
}

/// Keep white in the sampled layer too: mixing into an erased area must
/// pick up white paint, just as it does on a fresh pad.
fn white_paper(doc: &mut Document) {
    let (nx, ny) = doc.tile_grid();
    let layer = &mut doc.layers[0];
    for y in 0..ny {
        for x in 0..nx {
            let tile = layer
                .tiles
                .entry((x, y))
                .or_insert_with(|| Tile::filled([1.0; 4]));
            if tile.raw().iter().any(|p| p[3] < ONE) {
                for p in tile.raw_mut() {
                    let white = ONE - p[3];
                    *p = [p[0] + white, p[1] + white, p[2] + white, ONE];
                }
            }
        }
    }
}

impl App {
    fn pad_source_brush(&self) -> &BrushParams {
        if self.tool.canvas().is_some() || self.tool.selection_pen().is_some() || self.pen_active()
        {
            &self.brushes[Self::tool_index(ToolKind::Pencil)]
        } else {
            self.brush()
        }
    }

    pub(crate) fn pad_brush(&self) -> BrushParams {
        pad_brush(
            self.pad_source_brush(),
            self.color,
            self.bg_color,
            self.ui_cfg.scratchpad_size,
            self.transparent_paint,
        )
    }

    pub(crate) fn pick_pad(&mut self, at: Pos2) {
        if let Some(color) = self.scratch_pad.pick(at) {
            self.color = color;
            self.transparent_paint = false;
        }
    }

    pub(super) fn pad_input(&mut self, ui: &egui::Ui) {
        if self.modal_open() || self.menu.is_open() || self.menu.swallowing(ui.ctx()) {
            self.scratch_pad.interrupt_input();
            return;
        }
        let area = self.scratch_pad.area;
        let scale = self.metrics.scale;
        let local = |p: Pos2| ((p - area.min) / scale).to_pos2();
        let size = [
            (area.width() / scale).ceil() as u32,
            (area.height() / scale).ceil() as u32,
        ];
        let viewport = ui.ctx().viewport_id();
        let focused = ui.input(|i| i.viewport().focused != Some(false));
        if !focused
            && (self.scratch_pad.input.native_stroke
                || self.scratch_pad.picking.is_some_and(|(_, native)| native))
        {
            self.scratch_pad.interrupt_input();
        }
        let wintab = viewport == egui::ViewportId::ROOT && self.tablet.active();
        let backend = if wintab {
            self.ui_cfg.tablet_api
        } else {
            crate::ui::config::TabletApi::WindowsInk
        };
        let source = (viewport, backend);
        if self.scratch_pad.input_source != Some(source) {
            self.scratch_pad.interrupt_input();
            self.scratch_pad.input_source = Some(source);
        }
        let events = ui.input(|i| i.events.clone());
        let events = if self.scratch_pad.stroke.is_some() && self.scratch_pad.input.touch_fallback {
            events.into_iter().map(|e| (e, None)).collect()
        } else {
            self.brush_events(ui.ctx(), events, wintab)
        };
        // a tablet that gives pressures without positions (Linux)
        let polled = (wintab && self.tablet.pressure_only())
            .then(|| self.tablet.force())
            .flatten();
        for (ev, packet) in events {
            if packet.is_some() && !focused {
                continue;
            }
            if self.scratch_pad.input.tail
                && matches!(
                    ev,
                    egui::Event::PointerButton {
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        ..
                    }
                )
            {
                self.scratch_pad.finish();
            }
            if !self.scratch_pad.accepts_pointer(packet.is_some())
                && matches!(
                    ev,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerGone
                        | egui::Event::Touch { .. }
                        | egui::Event::PointerButton { .. }
                )
            {
                continue;
            }
            let touch = self.scratch_pad.touch_force;
            // The pad translates and uniformly scales screen coordinates.
            let angle = packet.and_then(|p| p.tip_angle).unwrap_or(0.0);
            let force_at = |pos| {
                packet
                    .map(|p| p.pressure)
                    .or(polled)
                    .or_else(|| touch.filter(|(at, _)| *at == pos).map(|(_, p)| p))
            };
            match ev {
                egui::Event::Touch {
                    phase: egui::TouchPhase::Cancel,
                    ..
                } => {
                    self.scratch_pad.interrupt_input();
                }
                egui::Event::Touch {
                    force, phase, pos, ..
                } => {
                    self.scratch_pad.touch_force = match phase {
                        egui::TouchPhase::End => None,
                        _ => force
                            .map(|f| f.clamp(0.0, 1.0))
                            .or_else(|| touch.map(|(_, p)| p))
                            .map(|p| (pos, p)),
                    };
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers,
                } if area.contains(pos)
                    && ui.clip_rect().contains(pos)
                    && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
                    && !self.busy() =>
                {
                    if button == egui::PointerButton::Secondary
                        || button == egui::PointerButton::Primary
                            && (modifiers.alt || self.tool.canvas() == Some(CanvasTool::Picker))
                    {
                        self.scratch_pad.finish();
                        self.scratch_pad.picking = Some((button, packet.is_some()));
                        self.pick_pad(local(pos));
                    } else if button == egui::PointerButton::Primary {
                        // Only native streams deliver post-lift hover. Touch
                        // still supplies contact pressure above.
                        let pen = packet.is_some();
                        let brush = self.pad_brush();
                        let key = self.ver1_key(
                            viewport,
                            pen,
                            brush
                                .details
                                .stabilizer_mode
                                .is_ver1(self.ui_cfg.ver1_stroke_taper),
                        );
                        self.scratch_pad.input.configure(key);
                        let level = if self.scratch_pad.input.filter.is_some() {
                            Level::Plain(1)
                        } else {
                            self.effective_stabilizer()
                        };
                        self.scratch_pad.begin(brush, size, level);
                        self.scratch_pad.input.touch_fallback = !pen && force_at(pos).is_some();
                        let point = self.pad_point(local(pos), force_at(pos), angle);
                        let point = self.scratch_pad.input.press(point, packet.is_some());
                        self.scratch_pad.extend(point);
                        self.note_color_used();
                    }
                }
                egui::Event::PointerMoved(pos) => {
                    if self.scratch_pad.picking.is_some() {
                        if area.contains(pos) {
                            self.pick_pad(local(pos));
                        }
                    } else if self.scratch_pad.stroke.is_some() {
                        // Keep captured coordinates outside the pad; the builder clips
                        // dabs, so leaving and re-entering never smears along its edge.
                        let point = self.pad_point(local(pos), force_at(pos), angle);
                        self.scratch_pad.packet(point);
                    } else if packet.is_some_and(|p| p.phase == PenPhase::Hover)
                        && area.contains(pos)
                        && ui.clip_rect().contains(pos)
                        && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
                    {
                        let enabled = self
                            .pad_source_brush()
                            .details
                            .stabilizer_mode
                            .is_ver1(self.ui_cfg.ver1_stroke_taper);
                        let key = self.ver1_key(viewport, true, enabled);
                        self.scratch_pad.input.configure(key);
                        let point = self.pad_point(local(pos), force_at(pos), angle);
                        if let Some(f) = &mut self.scratch_pad.input.filter {
                            f.packet(point);
                        }
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed: false,
                    ..
                } => {
                    if button == egui::PointerButton::Primary {
                        if self.scratch_pad.input.release() {
                            let point = self.pad_point(local(pos), Some(0.0), angle);
                            self.scratch_pad.packet(point);
                        } else {
                            self.scratch_pad.finish();
                        }
                        self.scratch_pad.touch_force = None;
                    }
                    if self.scratch_pad.picking == Some((button, packet.is_some())) {
                        self.scratch_pad.picking = None;
                    }
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) => {
                    self.scratch_pad.interrupt_input();
                }
                _ => {}
            }
        }
    }

    fn pad_point(&self, at: Pos2, force: Option<f32>, angle: f32) -> StrokePoint {
        let pressure = self.pressure_from(force);
        StrokePoint {
            x: at.x,
            y: at.y,
            pressure,
            tip_angle: Some(angle),
        }
    }
}

impl ScratchPad {
    fn accepts_pointer(&self, native: bool) -> bool {
        if self.stroke.is_some() {
            self.input.native_stroke == native
        } else {
            self.picking.is_none_or(|(_, owner)| owner == native)
        }
    }

    pub(super) fn interrupt_input(&mut self) {
        self.finish();
        self.input.configure(None);
        self.picking = None;
        self.touch_force = None;
    }

    fn packet(&mut self, point: StrokePoint) {
        if let Some(f) = &mut self.input.filter {
            let result = f.packet(point);
            if let Some(point) = result.point {
                self.extend(point);
            }
            if result.ended {
                self.finish();
            }
        } else {
            self.extend(point);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    fn pad() -> ScratchPad {
        ScratchPad::from_document(Document::new(128, 64, Some(Color::WHITE)).unwrap())
    }

    fn draw(pad: &mut ScratchPad, brush: BrushParams) {
        pad.begin(brush, [128, 64], Level::Plain(0));
        for x in [20.0, 40.0, 60.0, 80.0] {
            pad.extend(StrokePoint {
                x,
                y: 32.0,
                pressure: 1.0,
                tip_angle: None,
            });
        }
        pad.finish();
    }

    #[test]
    fn pad_scatter_uses_window_colors_and_pad_size() {
        let mut brush = ToolKind::Scatter.preset();
        brush
            .scatter
            .get_or_insert_with(Default::default)
            .fg_bg_jitter = 1.0;
        brush.details.background = None;
        let red = Color([255, 0, 0]);
        let blue = Color([0, 0, 255]);
        let paint = pad_brush(&brush, red, blue, 12.0, false);
        assert_eq!(paint.color, red);
        assert_eq!(paint.details.background, Some(blue));
        assert_eq!(paint.size, 12.0);
        assert_eq!(paint.tool, ToolKind::Scatter);
        let erase = pad_brush(&brush, red, blue, 200.0, true);
        assert_eq!(erase.tool, ToolKind::Eraser);
        assert_eq!(erase.size, 100.0);
        assert_eq!(brush.details.background, None);
    }

    #[test]
    fn interrupting_a_hidden_pad_releases_the_picker() {
        let mut pad = pad();
        pad.picking = Some((egui::PointerButton::Secondary, false));
        pad.touch_force = Some((Pos2::ZERO, 0.5));
        assert!(pad.input_active());
        pad.interrupt_input();
        assert!(!pad.input_active());
        assert!(pad.accepts_pointer(true));
        assert!(pad.touch_force.is_none());
    }

    #[test]
    fn pad_capture_keeps_one_source_and_source_loss_commits() {
        let mut pad = pad();
        let brush = ToolKind::Pencil.preset();
        let point = StrokePoint {
            x: 20.0,
            y: 20.0,
            pressure: 1.0,
            tip_angle: None,
        };
        pad.begin(brush.clone(), [128, 64], Level::Plain(0));
        pad.input.press(point, false);
        assert!(!pad.accepts_pointer(true), "pen hover during mouse drag");
        pad.extend(point);
        pad.finish();
        assert!(pad.can_undo());
        pad.input.filter = sumi_core::stabilizer::Ver1Input::new(Level::Plain(2), true);
        pad.begin(brush, [128, 64], Level::Plain(1));
        let start = pad.input.press(point, true);
        pad.extend(start);
        assert!(
            !pad.accepts_pointer(false),
            "synthetic pointer up during native capture"
        );
        assert!(pad.input.release());
        pad.interrupt_input();
        assert!(pad.can_undo() && !pad.input_active());
        assert!(pad.accepts_pointer(false) && !pad.input.tail);
    }

    #[test]
    fn ver1_pad_keeps_one_undo_step_across_the_pen_lift() {
        let mut pad = pad();
        let point = |x, pressure| StrokePoint {
            x,
            y: 32.0,
            pressure,
            tip_angle: None,
        };
        let mut filter = sumi_core::stabilizer::Ver1Input::new(Level::Plain(2), true).unwrap();
        filter.packet(point(20.0, 0.0));
        pad.input.filter = Some(filter);
        pad.begin(ToolKind::Pencil.preset(), [128, 64], Level::Plain(1));
        let start = pad.input.press(point(25.0, 1.0), true);
        pad.extend(start);
        pad.packet(point(32.0, 1.0));
        pad.packet(point(38.0, 1.0));
        assert!(pad.input.release());
        pad.packet(point(45.0, 0.0));
        pad.packet(point(51.0, 0.0));
        assert!(pad.input_active());
        assert!(!pad.can_undo());
        pad.packet(point(51.0, 0.0));
        assert!(!pad.input_active());
        assert_eq!(pad.undo.len(), 1);
        pad.undo();
        assert_eq!(pad.pick(pos2(33.0, 32.0)), Some(Color::WHITE));
    }

    #[test]
    fn failed_book_load_preserves_original_on_save() {
        let path =
            std::env::temp_dir().join(format!("sumi-pad-read-error-{}.png", std::process::id()));
        assert!(ScratchPad::read(&path, true).is_ok());
        assert!(ScratchPad::read(&path, false).is_err());
        std::fs::write(&path, b"unreadable PNG").unwrap();
        for allow_missing in [false, true] {
            let mut pad = ScratchPad::load(&path, allow_missing);
            assert!(pad.load_error.is_some());
            pad.grow(32, 32);
            pad.save(&path).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"unreadable PNG");
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn mixing_samples_pad_paint_and_eraser_returns_to_white() {
        let mut red = pad();
        let mut white = pad();
        draw(
            &mut red,
            BrushParams {
                color: Color([255, 0, 0]),
                size: 32.0,
                ..ToolKind::Pencil.preset()
            },
        );
        let brush = BrushParams {
            color: Color([0, 0, 255]),
            size: 16.0,
            blending: 0.8,
            ..ToolKind::Watercolor.preset()
        };
        draw(&mut red, brush.clone());
        draw(&mut white, brush);
        let a = red.pick(pos2(50.0, 32.0)).unwrap().0;
        let b = white.pick(pos2(50.0, 32.0)).unwrap().0;
        assert_ne!(a, b, "mixing must read the pad's own paint");
        assert!(
            a[0] > a[1] && a[2] > 0,
            "red and blue both contribute: {a:?}"
        );
        draw(
            &mut red,
            BrushParams {
                size: 32.0,
                ..ToolKind::Eraser.preset()
            },
        );
        assert_eq!(red.pick(pos2(50.0, 32.0)), Some(Color::WHITE));
        assert_eq!(red.doc.layers[0].pixel(50, 32)[3], 1.0);
    }

    #[test]
    fn history_is_bounded_and_new_strokes_discard_redo() {
        let mut pad = pad();
        for i in 0..HISTORY + 4 {
            draw(
                &mut pad,
                BrushParams {
                    color: Color([i as u8, 0, 0]),
                    size: 8.0,
                    ..ToolKind::Pencil.preset()
                },
            );
        }
        assert_eq!(pad.undo.len(), HISTORY);
        for _ in 0..HISTORY {
            pad.undo();
        }
        assert!(!pad.can_undo() && pad.can_redo());
        draw(&mut pad, ToolKind::Pencil.preset());
        assert!(!pad.can_redo());
    }

    #[test]
    fn smaller_view_clips_strokes_without_destroying_hidden_pixels() {
        let mut pad = pad();
        draw(
            &mut pad,
            BrushParams {
                size: 12.0,
                ..ToolKind::Pencil.preset()
            },
        );
        let hidden = pad.pick(pos2(70.0, 32.0));
        pad.begin(
            BrushParams {
                color: Color([255, 0, 0]),
                size: 30.0,
                ..ToolKind::Pencil.preset()
            },
            [50, 64],
            Level::Plain(0),
        );
        for x in [20.0, 80.0, 20.0] {
            pad.extend(StrokePoint {
                x,
                y: 32.0,
                pressure: 1.0,
                tip_angle: None,
            });
        }
        pad.finish();
        assert_eq!(pad.pick(pos2(70.0, 32.0)), hidden);
        pad.grow(300, 70);
        pad.undo();
        assert_eq!(pad.size(), [300, 70]);
        assert_eq!(pad.pick(pos2(280.0, 50.0)), Some(Color::WHITE));
        assert_eq!(pad.pick(pos2(70.0, 32.0)), hidden);
    }
}
