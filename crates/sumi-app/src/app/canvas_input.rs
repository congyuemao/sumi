//! Canvas events to the view and the tools (the events themselves come
//! from `canvas_events`).
//! Cursor-anchored zoom clicking adapted from GrazySAI paint-app/main.rs,
//! commit 0dece6f (MIT), see THIRD-PARTY-NOTICES.md.

use super::canvas_events::{CanvasEvent, PenFrame};
use super::tools_store::{ClickZoom, DragZoom};
use super::*;
use crate::tablet::{PenPacket, PenPhase};

pub(super) struct ZoomGesture {
    pub start: Pos2,
    pub end: Pos2,
    pub dragging: bool,
    pub mode: DragZoom,
    click: ClickZoom,
    view: crate::canvas::View,
}

/// `numerator / denominator` in 16.16 fixed point, truncated.
const fn fixed_16_16(numerator: u32, denominator: u32) -> u32 {
    (numerator << 16) / denominator
}

/// The zoom levels a zoom click steps through, the same 28 steps as SAI 2,
/// stored as 16.16 fixed point truncated (so 1/96 is 682/65536).
const CLICK_ZOOM_LEVELS: [u32; 28] = {
    const FRACTIONS: [(u32, u32); 28] = [
        (1, 128),
        (1, 96),
        (1, 64),
        (1, 48),
        (1, 32),
        (1, 24),
        (1, 16),
        (1, 12),
        (1, 8),
        (1, 6),
        (1, 4),
        (1, 3),
        (1, 2),
        (3, 4),
        (1, 1),
        (3, 2),
        (2, 1),
        (3, 1),
        (4, 1),
        (5, 1),
        (6, 1),
        (8, 1),
        (10, 1),
        (12, 1),
        (16, 1),
        (20, 1),
        (26, 1),
        (32, 1),
    ];
    let mut levels = [0; 28];
    let mut i = 0;
    while i < levels.len() {
        levels[i] = fixed_16_16(FRACTIONS[i].0, FRACTIONS[i].1);
        i += 1;
    }
    levels
};

fn press_in_canvas(area: Rect, clip: Rect, pos: Pos2) -> bool {
    area.intersect(clip).contains(pos)
}

/// Follow the fingers on the canvas (`first` is the one that began the
/// touch); `true` when another comes down while something is being dragged.
/// Two fingers pinch to zoom, so what the first one has painted so far was
/// not meant as a line. A pen reports a pressure and is left alone.
fn second_finger(
    first: &mut Option<egui::TouchId>,
    id: egui::TouchId,
    force: Option<f32>,
    phase: egui::TouchPhase,
    idle: bool,
) -> bool {
    use egui::TouchPhase;
    match phase {
        TouchPhase::Start if force.is_some() => {}
        TouchPhase::Start if idle => *first = Some(id),
        TouchPhase::Start => return first.is_some_and(|f| f != id),
        TouchPhase::End | TouchPhase::Cancel if *first == Some(id) => *first = None,
        _ => {}
    }
    false
}

/// What all events of one frame on one canvas view share.
struct CanvasFrame<'a> {
    ctx: &'a egui::Context,
    resp: &'a egui::Response,
    area: Rect,
    clip: Rect,
    viewport: egui::ViewportId,
    main_view: bool,
    /// Space is held for panning: presses go to the view.
    space: bool,
    mods: Modifiers,
    /// The right button opens the perspective guide menu.
    guide_menu: bool,
    /// A ruler's menu is open on the canvas: a press only closes it.
    menu_open: bool,
}

impl CanvasFrame<'_> {
    /// Whether `pos` is over this view: a pen packet is hit-tested against
    /// the view's layer itself, a mouse event uses egui's hover.
    fn over(&self, pos: Pos2, packet: bool) -> bool {
        if packet {
            self.area.contains(pos) && self.ctx.layer_id_at(pos) == Some(self.resp.layer_id)
        } else {
            self.resp.hovered()
        }
    }
}

impl App {
    // The magnifier has its own SAI range (1/128..32); keep the anchor in
    // canvas coordinates, including in rotated and mirrored floating views.
    fn magnifier_zoom(&mut self, area: Rect, at: Pos2, zoom: f32) {
        let anchor = self.view.to_canvas(area, at);
        // Truncate the zoom to 16.16 fixed point, as in SAI 2.
        // The next click compares against this same fixed-point scale.
        self.view.zoom = (zoom * 65536.0).floor() / 65536.0;
        self.view.offset += at - self.view.to_screen(area, anchor);
    }

    pub(super) fn canvas_input(
        &mut self,
        ui: &egui::Ui,
        area: Rect,
        resp: &egui::Response,
        main_view: bool,
    ) {
        let ctx = ui.ctx().clone();
        // Asked before the menu is drawn, which closes it after a quick click.
        let menu_open = main_view && resp.context_menu_opened();
        let guide_menu =
            main_view && !self.busy() && !self.modal_open() && self.perspective_context(resp, area);
        if main_view {
            self.doc.grids.pixels_per_point = ctx.pixels_per_point();
            self.symmetry_context(resp);
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.cancel_symmetry_drag();
                self.cancel_perspective_drag();
            }
        }
        let viewport = ctx.viewport_id();
        // An idle polygon stores canvas coordinates, so its next corner may
        // come from any view. Only a held pointer needs viewport capture.
        if !self.busy() {
            self.doc.canvas_gesture = None;
        }
        // a click that closed a menu does not paint
        if self.modal_open() || self.menu.is_open() || self.menu.swallowing(&ctx) {
            // The release will not get here, so a drag that this view owns
            // ends now. It would otherwise go on without the button.
            if (self.ver1_input.tail || self.ver1_input.native_stroke || self.gesture_active())
                && self.doc.canvas_gesture == Some(viewport)
            {
                self.release_canvas_input(viewport);
            }
            return;
        }
        if !self.mcp_running()
            && main_view
            && self
                .doc
                .canvas_gesture
                .is_none_or(|owner| owner == viewport)
        {
            self.pen_keys(&ctx, resp.double_clicked());
        }
        let (events, scroll, zoom_delta, space, hover, mods) = ctx.input(|i| {
            (
                i.events.clone(),
                i.smooth_scroll_delta.y,
                i.zoom_delta(),
                self.text_edit.is_none() && i.key_down(Key::Space) && self.ui_cfg.space_pan,
                i.pointer.hover_pos(),
                self.canvas_modifiers(i.modifiers),
            )
        });

        self.view_gestures(area, resp, hover, scroll, zoom_delta, space, mods);

        if self.mcp_running() {
            return;
        }

        // Native windows have independent pointer streams. In particular, a
        // PointerGone from the main window must not end a floating-view stroke.
        if self
            .doc
            .canvas_gesture
            .is_some_and(|owner| owner != viewport)
            || (!main_view && self.main_view_tool())
        {
            return;
        }
        let (events, mut pen) = self.pen_frame(&ctx, events, main_view, viewport);
        let frame = CanvasFrame {
            ctx: &ctx,
            resp,
            area,
            clip: ui.clip_rect(),
            viewport,
            main_view,
            space,
            mods,
            guide_menu,
            menu_open,
        };
        let mut changed = false;
        for (ev, packet) in &events {
            if self.modal_open() {
                break;
            }
            if let Some(event) = self.canvas_event(ev, *packet) {
                changed |= self.canvas_dispatch(event, *packet, &frame, &mut pen);
            }
        }
        self.end_pen_frame();
        if let Some(d) = self.doc.sel_drag.as_mut()
            && d.shape != SelShape::Lasso
            && d.pressed
            && d.points.len() == 2
            && let Some(at) = d.hover
        {
            d.update_box(at, mods);
        }
        self.shape_modifiers(mods);
        if changed {
            self.refresh_stroke_tiles(&ctx);
        }
        if !events.is_empty() {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    /// The view and tool layer: one canvas event goes to whatever it is
    /// for. The checks run when the event comes up, since the events
    /// before it in the frame can start or end a gesture.
    fn canvas_dispatch(
        &mut self,
        event: CanvasEvent,
        packet: Option<PenPacket>,
        f: &CanvasFrame,
        pen: &mut PenFrame,
    ) -> bool {
        let viewport = f.viewport;
        match event {
            CanvasEvent::Touch {
                id,
                force,
                phase,
                pos,
            } if f.resp.hovered() || self.doc.canvas_gesture == Some(viewport) => {
                return self.touch(f.area, id, force, phase, pos, f.mods, pen.wintab, viewport);
            }
            CanvasEvent::Press { pos, mods } => {
                // a new press ends a Ver.1 stroke still drawing its tail
                if self.ver1_input.tail {
                    self.finish_stroke();
                    self.doc.canvas_gesture = None;
                }
                if !f.space
                    && !f.menu_open
                    && f.over(pos, packet.is_some())
                    && press_in_canvas(f.area, f.clip, pos)
                    && !self.busy()
                {
                    if let Some(p) = pen.press_pressure(packet) {
                        self.doc.pen_force = Some(p);
                    }
                    self.doc.canvas_gesture = Some(viewport);
                    self.shortcut_canvas_drag_started();
                    return self.press(f.area, pos, self.canvas_modifiers(mods), f.main_view);
                }
            }
            // the right button picks a color (SAI)
            CanvasEvent::SecondaryPress { pos }
                if !f.space
                    && f.resp.hovered()
                    && press_in_canvas(f.area, f.clip, pos)
                    && !self.busy() =>
            {
                self.secondary_press(f.area, pos, f.guide_menu, f.main_view, viewport);
            }
            CanvasEvent::SecondaryRelease if self.doc.canvas_gesture == Some(viewport) => {
                self.doc.drag.stop_picking();
            }
            CanvasEvent::Move { pos }
                if self.doc.canvas_gesture == Some(viewport) || f.over(pos, packet.is_some()) =>
            {
                if let Some(p) = pen.move_pressure(packet) {
                    self.doc.pen_force = Some(p);
                }
                if packet.is_some_and(|p| p.phase == PenPhase::Hover) {
                    self.canvas_hover(viewport, f.area, pos);
                }
                return self.pointer_moved(f.area, pos, f.mods);
            }
            CanvasEvent::Release { pos, mods } if self.doc.canvas_gesture == Some(viewport) => {
                return self.primary_release(
                    f.area,
                    pos,
                    self.canvas_modifiers(mods),
                    packet.is_none(),
                    pen.pressure_only,
                );
            }
            CanvasEvent::Gone => {
                if self.doc.canvas_gesture == Some(viewport) {
                    self.release();
                    self.doc.pen_force = None;
                }
                self.ver1_input.configure(None);
            }
            CanvasEvent::FocusLost => self.release_canvas_input(viewport),
            _ => {}
        }
        false
    }

    /// Wheel and pinch zoom, Alt+Space or 旋转视图 turning, and panning with
    /// the middle button, Space or 抓手. These move the view only, so they
    /// also run while an MCP call holds the document.
    #[allow(clippy::too_many_arguments)]
    fn view_gestures(
        &mut self,
        area: Rect,
        resp: &egui::Response,
        hover: Option<Pos2>,
        scroll: f32,
        zoom_delta: f32,
        space: bool,
        mods: Modifiers,
    ) {
        // Zoom with the wheel (or pinch / Ctrl+wheel) around the pointer.
        if resp.hovered()
            && let Some(at) = hover
        {
            if scroll != 0.0 {
                let at = if self.ui_cfg.wheel_center {
                    area.center()
                } else {
                    at
                };
                let direction = if self.ui_cfg.reverse_wheel { -1.0 } else { 1.0 };
                self.view
                    .zoom_at(area, at, (scroll * direction * 0.002).exp());
                self.auto_fit = false;
            }
            if zoom_delta != 1.0 {
                self.view.zoom_at(area, at, zoom_delta);
                self.auto_fit = false;
            }
        }
        // Alt+Space+drag turns the view around the middle of the canvas
        // area; Alt+Space+right click puts it back (SAI).
        let turning = space && mods.alt && !self.ui_cfg.alt_space_system_menu;
        // The 旋转视图 and 抓手 tools turn or pan with an unmodified left
        // drag, as in SAI 2. Holding Shift or Alt disables that gesture.
        let plain = !mods.command && !mods.ctrl && !mods.alt && !mods.shift;
        let tool_turn = plain && self.tool.canvas() == Some(CanvasTool::Rotate);
        let tool_pan = plain && self.tool.canvas() == Some(CanvasTool::Hand);
        if (turning || tool_turn)
            && resp.dragged_by(egui::PointerButton::Primary)
            && (!self.busy() || self.mcp_running())
            && let Some(at) = hover
        {
            let c = area.center();
            let (now, before) = (at - c, at - resp.drag_delta() - c);
            if now.length() > 4.0 && before.length() > 4.0 {
                let delta = now.y.atan2(now.x) - before.y.atan2(before.x);
                self.view.rotate_at(area, c, delta);
                self.auto_fit = false;
            }
        } else if resp.dragged_by(egui::PointerButton::Middle)
            || (tool_pan && resp.dragged_by(egui::PointerButton::Primary) && !self.busy())
            || (space
                && !(mods.alt && self.ui_cfg.alt_space_system_menu)
                && resp.dragged_by(egui::PointerButton::Primary)
                && !self.busy())
        {
            // Pan with the middle button, or Space + drag.
            self.view.offset += resp.drag_delta();
            self.auto_fit = false;
        }
        if turning && resp.secondary_clicked() {
            self.view.set_angle(area, 0.0);
        }
    }

    /// A touch or pen contact through egui (Windows Ink): pressure, and
    /// the lift-off point of a free-transform drag.
    #[allow(clippy::too_many_arguments)]
    fn touch(
        &mut self,
        area: Rect,
        id: egui::TouchId,
        force: Option<f32>,
        phase: egui::TouchPhase,
        pos: Pos2,
        mods: Modifiers,
        wintab: bool,
        viewport: egui::ViewportId,
    ) -> bool {
        if !wintab {
            let by_finger = self.doc.drag.stroke().is_some()
                && !self.ver1_input.native_stroke
                && !self.ver1_input.touch_fallback;
            let idle = self.doc.drag.is_none();
            if second_finger(&mut self.doc.finger, id, force, phase, idle) && by_finger {
                self.cancel_stroke();
            }
        }
        let mut changed = false;
        // egui-winit synthesizes the button release at the last
        // pointer position: a transform takes the lift-off point
        if phase == egui::TouchPhase::End
            && self
                .doc
                .transform
                .as_ref()
                .is_some_and(|t| t.drag.is_some())
        {
            changed |= self.pointer_moved(area, pos, mods);
        }
        if !wintab {
            crate::ui::pen::observe_touch(id.0);
            self.doc.pen_force = match phase {
                egui::TouchPhase::End | egui::TouchPhase::Cancel => None,
                _ => force.map(|f| f.clamp(0.0, 1.0)).or(self.doc.pen_force),
            };
        }
        if phase == egui::TouchPhase::Cancel {
            self.release_canvas_input(viewport);
        }
        changed
    }

    /// Drop the stroke being drawn, leaving no undo step.
    pub(crate) fn cancel_stroke(&mut self) {
        self.ver1_input.finish();
        self.doc.tiles.end_stroke();
        if let Some(s) = self.doc.drag.take_stroke() {
            let preview = s.builder.preview(s.layer);
            let shown = preview.tiles.keys().chain(preview.mask.keys());
            self.doc.stale_tiles.extend(shown.copied());
            self.doc.tiles.preview_layer = Some(s.layer);
        }
    }

    /// The right button: resets the view with the view tools, reads a
    /// line's settings with 修改线, otherwise picks a color.
    fn secondary_press(
        &mut self,
        area: Rect,
        pos: Pos2,
        guide_menu: bool,
        main_view: bool,
        viewport: egui::ViewportId,
    ) {
        let c = self.view.to_canvas(area, pos);
        if guide_menu || (main_view && self.selected_symmetry_ruler().is_some()) {
            return;
        }
        // Right-clicking 旋转视图 resets the angle. With 放大视图
        // or 抓手, it returns the view to its home position.
        match self.tool.canvas() {
            Some(CanvasTool::Rotate) => {
                self.view.set_angle(area, 0.0);
                return;
            }
            Some(CanvasTool::Zoom | CanvasTool::Hand) => {
                self.reset_view_position();
                return;
            }
            _ => {}
        }
        // 修改线: the right button reads a line's settings (SAI)
        if self.pen_active() && self.pen.tool == pen::PenTool::Weight && self.pen_read_line(c) {
            return;
        }
        // the right button picks only when no drag is under way
        if self.doc.drag.is_none() {
            self.doc.drag = Some(Drag::Pick);
        }
        self.doc.canvas_gesture = Some(viewport);
        self.pick_at(c);
    }

    /// The left button comes up: the last position goes to whatever is
    /// being dragged, then the drag ends (a WinTab Ver.1 stroke may take a
    /// last zero-pressure sample first).
    fn primary_release(
        &mut self,
        area: Rect,
        pos: Pos2,
        mods: Modifiers,
        from_pointer: bool,
        pressure_only: bool,
    ) -> bool {
        let mut changed = false;
        self.drag_symmetry_ruler(self.view.to_canvas(area, pos), mods.shift);
        self.drag_perspective_ruler(self.view.to_canvas(area, pos), mods.shift);
        self.drag_grid(self.view.to_canvas(area, pos), mods.shift);
        if self.zoom_drag.is_some() {
            self.update_zoom_drag(area, pos);
            self.finish_zoom(area);
        }
        if self.doc.drag.move_drag().is_some()
            || self
                .doc
                .transform
                .as_ref()
                .is_some_and(|t| t.drag.is_some())
            || self
                .doc
                .sel_drag
                .as_ref()
                .is_some_and(|d| d.shape != SelShape::Lasso)
        {
            self.pointer_moved(area, pos, mods);
        }
        self.update_path_geometry(self.view.to_canvas(area, pos));
        self.drag_text(self.view.to_canvas(area, pos));
        self.drag_shape(self.view.to_canvas(area, pos), mods);
        self.drag_brush_size(area, pos);
        if self.doc.drag.stroke().is_some() && self.ver1_input.release() {
            self.doc.pen_force = Some(0.0);
            changed |= self.extend_stroke(area, pos);
        } else {
            self.release();
        }
        if pressure_only && from_pointer {
            self.tablet.reset_sample();
        }
        self.doc.pen_force = None;
        changed
    }

    /// Closing or losing the owning window cannot leave a captured drag behind.
    pub(super) fn release_canvas_input(&mut self, viewport: egui::ViewportId) {
        if self
            .doc
            .canvas_gesture
            .is_none_or(|owner| owner == viewport)
        {
            self.ver1_input.configure(None);
        }
        if viewport == egui::ViewportId::ROOT {
            self.tablet.reset_sample();
        }
        if self.doc.canvas_gesture == Some(viewport) {
            self.release();
            self.doc.sel_drag = None;
            self.doc.pen_force = None;
            self.doc.canvas_gesture = None;
        }
    }

    /// The primary button went down on the canvas.
    fn press(&mut self, area: Rect, pos: Pos2, m: Modifiers, main_view: bool) -> bool {
        self.follow_pen_end();
        if (m.command || m.ctrl)
            && m.alt
            && self.tool.canvas().is_none()
            && self.selected_grid().is_none()
            && !self.pen_active()
        {
            self.begin_brush_size_drag(area, pos);
            return false;
        }
        let c = self.view.to_canvas(area, pos);
        if self.press_open_edit(area, pos, c, m) || self.press_ruler(area, pos, m, main_view) {
            return false;
        }
        if self.tool.canvas() == Some(CanvasTool::Text) {
            if main_view {
                self.begin_text(c, m);
            }
            return false;
        }
        // Ctrl+drag on a ruler or the symmetry edits it (SAI)
        if main_view
            && m.command
            && !m.alt
            && let Some(g) = self.grab_guide(area, pos)
        {
            self.doc.drag = Some(Drag::Guide(g));
            return false;
        }
        if self.pen_active() {
            return self.pen_layer_press(area, pos, c, m);
        }
        if self.tool.canvas() == Some(CanvasTool::Shape) {
            self.begin_shape(c, m);
            return false;
        }
        if matches!(
            self.tool.canvas(),
            Some(CanvasTool::Zoom | CanvasTool::Rotate | CanvasTool::Hand)
        ) {
            self.view_tool_press(pos, c, m);
            return false;
        }
        if self.press_move_or_pick(c, m) {
            return false;
        }
        self.tool_press(area, pos, c, m)
    }

    /// A press on an edit still open from an earlier gesture: the next
    /// corner of a click-mode lasso, or a handle of the free transform.
    fn press_open_edit(&mut self, area: Rect, pos: Pos2, c: Pos2, m: Modifiers) -> bool {
        // lasso in click mode: add a corner, or close on the first one
        if let Some(d) = self.doc.sel_drag.as_mut()
            && d.polygon
        {
            let first = self.view.to_screen(area, d.points[0]);
            if d.points.len() >= 3 && first.distance(pos) <= 6.0 {
                self.finish_selection();
            } else {
                d.points.push(c);
                d.pressed = true;
            }
            return true;
        }
        if let Some(t) = self.doc.transform.as_mut() {
            let pixel_deform = m.command
                && self
                    .doc
                    .editor
                    .document()
                    .layer(t.layer)
                    .is_ok_and(|l| l.linework.is_none());
            let h = t.grab(c, HANDLE_RADIUS / self.view.zoom, pixel_deform);
            if h != crate::xform::Handle::Inactive {
                t.drag = Some((h, c));
            }
            return true;
        }
        false
    }

    /// A press that edits the selected symmetry ruler, perspective ruler or
    /// perspective grid (only the main view grabs them).
    fn press_ruler(&mut self, area: Rect, pos: Pos2, m: Modifiers, main_view: bool) -> bool {
        if main_view && self.grab_symmetry_ruler(area, pos, m) {
            return true;
        }
        if self.selected_perspective_ruler().is_some() && (m.ctrl || m.command || m.alt) {
            if main_view {
                self.grab_perspective_ruler(area, pos, m.alt);
            }
            return true;
        }
        if self.selected_grid().is_some() && (m.ctrl || m.command || m.alt || m.shift) {
            if main_view {
                self.grab_grid(area, pos, m);
            }
            return true;
        }
        false
    }

    /// A pen layer: its own tools (Alt+click still picks a color while
    /// drawing lines).
    fn pen_layer_press(&mut self, area: Rect, pos: Pos2, c: Pos2, m: Modifiers) -> bool {
        let lines = matches!(
            self.pen.tool,
            pen::PenTool::Pen | pen::PenTool::Curve | pen::PenTool::Polyline
        );
        if m.alt && !m.shift && !m.command && !m.ctrl && lines && self.ui_cfg.alt_pick {
            self.doc.drag = Some(Drag::Pick);
            self.pick_at(c);
            return false;
        }
        self.pen_press(area, pos, m)
    }

    /// The zoom, rotate and hand tools: Ctrl moves or picks a layer, a plain
    /// zoom-tool press starts a click or box zoom.
    fn view_tool_press(&mut self, pos: Pos2, c: Pos2, m: Modifiers) {
        let g = self.tool_gestures;
        // The zoom, rotate and hand tools share the
        // usual Ctrl and Ctrl+Shift left-button gestures for moving
        // or picking a layer.
        if m.command || m.ctrl {
            if !m.alt {
                self.begin_move(c, m.shift || g.ctrl_pick);
            }
            // Ctrl+Alt belongs to selection-mask movement in SAI.
            return;
        }
        // Shift (and, for the view tools, Alt) slots are empty; the bare
        // rotate/hand drag is handled with the other view gestures.
        if m.shift || self.tool.canvas() != Some(CanvasTool::Zoom) {
            return;
        }
        let click = match (g.zoom_click, m.alt) {
            (ClickZoom::In, true) => ClickZoom::Out,
            (ClickZoom::Out, true) => ClickZoom::In,
            (mode, _) => mode,
        };
        // Check the box-zoom switches after applying Alt to the click direction, as in SAI 2.
        let mode = if g.zoom_drag == DragZoom::Box
            && ((click == ClickZoom::In && !g.box_in) || (click == ClickZoom::Out && !g.box_out))
        {
            DragZoom::None
        } else {
            g.zoom_drag
        };
        self.zoom_drag = Some(ZoomGesture {
            start: pos,
            end: pos,
            view: self.view,
            mode,
            click,
            dragging: false,
        });
    }

    /// The gestures every raster tool shares: picking or moving a layer
    /// (Ctrl, the move tool, the marquee's cut) and Alt+click color picking.
    fn press_move_or_pick(&mut self, c: Pos2, m: Modifiers) -> bool {
        let ctrl = m.command || m.ctrl;
        let marquee = self.tool.canvas() == Some(CanvasTool::Rect);
        let moving = self.tool.canvas() == Some(CanvasTool::Move);
        let g = self.tool_gestures;
        let pick = !m.alt
            && ((moving && ((ctrl && g.ctrl_pick) || (!ctrl && g.pick_plain)))
                || (marquee && ctrl && g.marquee_pick));
        if pick {
            self.begin_move(c, true);
            return true;
        }
        if marquee
            && g.marquee_cut
            && !ctrl
            && !m.shift
            && !m.alt
            && self
                .doc
                .editor
                .document()
                .selection()
                .get(c.x.floor() as i32, c.y.floor() as i32)
                > 0.0
        {
            self.begin_move(c, false);
            return true;
        }
        // Ctrl+drag moves with any tool (SAI)
        if ctrl && !m.alt {
            self.begin_move(c, false);
            return true;
        }
        // Alt+click picks a color with the brushes (SAI)
        if m.alt && self.alt_picks() && self.ui_cfg.alt_pick {
            self.doc.drag = Some(Drag::Pick);
            self.pick_at(c);
            return true;
        }
        false
    }

    /// The press of the current tool itself; `true` when a stroke began.
    fn tool_press(&mut self, area: Rect, pos: Pos2, c: Pos2, m: Modifiers) -> bool {
        let combine = Combine::from_modifiers(m.shift, m.alt);
        match self.tool.canvas() {
            Some(
                CanvasTool::Shape
                | CanvasTool::Text
                | CanvasTool::Zoom
                | CanvasTool::Rotate
                | CanvasTool::Hand,
            ) => false,
            Some(CanvasTool::Move) => {
                if self.tool_gestures.cut_plain {
                    self.begin_move(c, false);
                }
                false
            }
            Some(CanvasTool::Rect) => {
                let shape = if self.selection_ellipse {
                    SelShape::Ellipse
                } else {
                    SelShape::Rect
                };
                self.doc.sel_drag = Some(SelDrag::new(shape, c, combine));
                false
            }
            Some(CanvasTool::Lasso) => {
                let mut drag = SelDrag::new(SelShape::Lasso, c, combine);
                drag.polygon = self.tool_gestures.lasso_mode == tools_store::LassoMode::Polygon;
                self.doc.sel_drag = Some(drag);
                false
            }
            Some(CanvasTool::Wand) => {
                self.wand_click(c, combine);
                false
            }
            Some(CanvasTool::Bucket) => {
                self.bucket_at(c);
                false
            }
            Some(CanvasTool::Gradient) => {
                self.begin_gradient(c);
                false
            }
            Some(CanvasTool::Picker) => {
                if self.tool_gestures.picker_drag {
                    self.doc.drag = Some(Drag::Pick);
                }
                self.pick_at(c);
                false
            }
            None if m.shift => self.straight_line(area, pos),
            None => self.begin_stroke(area, pos),
        }
    }

    /// Shift+click with a brush: a straight stroke from the end of the last
    /// stroke on this layer to here (SAI); a plain click when there is none.
    fn straight_line(&mut self, area: Rect, pos: Pos2) -> bool {
        let Some((layer, from)) = self
            .doc
            .last_stroke_end
            .filter(|(l, _)| *l == self.doc.active_layer)
        else {
            return self.begin_stroke(area, pos);
        };
        let to = self.canvas_point(area, pos, self.pressure());
        let target = self.edit_target();
        // check locks, folders and hidden layers the way a stroke does
        if !self.can_paint(target) {
            return false;
        }
        self.note_color_used();
        let brush = self.stroke_brush();
        self.apply(Command::Stroke {
            layer,
            brush,
            points: vec![from, to],
            target,
            symmetry: self.stroke_symmetry(),
        });
        self.doc.last_stroke_end = Some((layer, to));
        false
    }

    fn pointer_moved(&mut self, area: Rect, pos: Pos2, m: Modifiers) -> bool {
        if self.zoom_drag.is_some() {
            self.update_zoom_drag(area, pos);
            return false;
        }
        if self.drag_brush_size(area, pos) {
            return false;
        }
        let c = self.view.to_canvas(area, pos);
        if self.doc.drag.picking() {
            self.pick_at(c);
            return false;
        }
        if self.drag_symmetry_ruler(c, m.shift)
            || self.drag_perspective_ruler(c, m.shift)
            || self.drag_grid(c, m.shift)
        {
            return false;
        }
        if self.doc.drag.stroke().is_some() {
            return self.extend_stroke(area, pos);
        }
        if self.pen_dragging() {
            return self.pen_moved(area, pos, m);
        }
        if self.doc.drag.guide_drag().is_some() {
            self.drag_guide(area, pos);
            return false;
        }
        if self.drag_text(c) {
            return false;
        }
        if self.drag_shape(c, m) {
            return false;
        }
        if self.drag_gradient(c) {
            return false;
        }
        if let Some(d) = self.doc.sel_drag.as_mut() {
            let start = self.view.to_screen(area, d.start);
            if d.pressed {
                d.travel = d.travel.max(if d.shape == SelShape::Lasso {
                    start.distance(pos)
                } else {
                    (start - pos).abs().max_elem()
                });
                match d.shape {
                    SelShape::Rect | SelShape::Ellipse => {
                        // A new marquee needs one unit of travel beyond the move distance, as in SAI 2.
                        if d.travel >= f32::from(self.ui_cfg.move_distance) + 1.0 {
                            d.update_box(c, m);
                        }
                    }
                    SelShape::Lasso
                        if self.tool_gestures.lasso_mode != tools_store::LassoMode::Polygon =>
                    {
                        d.points.push(c)
                    }
                    SelShape::Lasso => {}
                }
            }
            d.hover = Some(c);
            return false;
        }
        if let Some(d) = self.doc.drag.move_drag_mut() {
            let delta = c - d.start;
            self.move_started |=
                (pos - self.view.to_screen(area, d.start)).abs().max_elem() >= self.move_threshold;
            if self.move_started {
                d.offset = (delta.x.round() as i32, delta.y.round() as i32);
            }
            return false;
        }
        if let Some(t) = self.doc.transform.as_mut()
            && let Some((h, from)) = t.drag
            && from != c
        {
            t.drag_to(h, from, c, m.shift);
            t.drag = Some((h, c));
        }
        false
    }

    fn update_zoom_drag(&mut self, area: Rect, pos: Pos2) {
        let Some(z) = self.zoom_drag.as_mut() else {
            return;
        };
        z.end = pos;
        let delta = pos - z.start;
        // A zoom drag starts when movement on either axis reaches the threshold, as in SAI 2.
        // Sumi also checks on release (native release dispatch unconfirmed).
        // A stationary click has no drag sample.
        let distance = delta.abs().max_elem();
        z.dragging |= distance > 0.0 && distance >= f32::from(self.ui_cfg.zoom_distance);
        if z.mode == DragZoom::Scrub && z.dragging {
            // SAI 2 uses a base-2 log scale for scrub zoom and reverses vertical travel.
            // Sumi measures the distance in egui points (native DPI scale unconfirmed).
            let travel = if self.tool_gestures.scrub_vertical {
                -delta.y
            } else {
                delta.x
            };
            let at = if self.tool_gestures.scrub_anchor {
                z.start
            } else {
                area.center()
            };
            self.view = z.view;
            let target = (z.view.zoom * (travel / 40.0).exp2()).clamp(1.0 / 128.0, 32.0);
            self.magnifier_zoom(area, at, target);
            self.auto_fit = false;
        }
    }

    fn finish_zoom(&mut self, area: Rect) {
        let Some(z) = self.zoom_drag.take() else {
            return;
        };
        if z.dragging && z.mode == DragZoom::Box {
            let bounds = Rect::from_two_pos(z.start, z.end);
            if bounds.width() > 0.0 || bounds.height() > 0.0 {
                let center = self.view.to_canvas(area, bounds.center());
                let factor = (area.width() / bounds.width()).min(area.height() / bounds.height());
                let target = (self.view.zoom * factor).clamp(1.0 / 128.0, 32.0);
                self.magnifier_zoom(area, bounds.center(), target);
                self.view.center_on(area, center);
                self.auto_fit = false;
            }
        } else if !z.dragging || z.mode == DragZoom::None {
            let levels = CLICK_ZOOM_LEVELS.map(|v| v as f32 / 65536.0);
            let next = match z.click {
                ClickZoom::In => levels.into_iter().find(|&v| v > self.view.zoom),
                ClickZoom::Out => levels.into_iter().rev().find(|&v| v < self.view.zoom),
                ClickZoom::None => None,
            };
            if let Some(next) = next {
                self.magnifier_zoom(area, z.start, next);
                self.auto_fit = false;
            }
        }
    }

    fn release(&mut self) {
        self.zoom_drag = None;
        self.brush_size_drag = None;
        self.doc.drag.stop_picking();
        self.pen_release();
        self.doc.drag.take_guide_drag();
        self.doc.drag.take_grid_drag();
        self.release_gradient();
        self.finish_shape();
        self.doc.drag.take_text_drag();
        if self.doc.drag.stroke().is_some() {
            self.finish_stroke();
        }
        if let Some(d) = self.doc.sel_drag.as_mut()
            && d.pressed
        {
            d.pressed = false;
            if !d.polygon {
                if d.shape == SelShape::Lasso
                    && self.tool_gestures.lasso_mode == tools_store::LassoMode::Hybrid
                    && d.travel < 4.0
                {
                    // a click: corner-by-corner lasso
                    d.polygon = true;
                    d.points.truncate(1);
                } else {
                    self.finish_selection();
                }
            }
        }
        if self.doc.drag.move_drag().is_some() {
            self.finish_move();
        }
        if let Some(t) = self.doc.transform.as_mut() {
            t.drag = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn a_second_finger_ends_the_first_ones_stroke() {
        use egui::{TouchId, TouchPhase::*};
        let (a, b) = (TouchId(1), TouchId(2));
        let mut first = None;
        assert!(!second_finger(&mut first, a, None, Start, true));
        assert!(!second_finger(&mut first, a, None, Move, false));
        assert!(second_finger(&mut first, b, None, Start, false));
        assert!(!second_finger(&mut first, b, None, End, false));
        assert!(!second_finger(&mut first, a, None, End, false));
        assert_eq!(first, None);
        // with the first finger up again, or a pen, there is no pinch
        assert!(!second_finger(&mut first, b, None, Start, false));
        assert!(!second_finger(&mut first, a, Some(0.5), Start, true));
        assert_eq!(first, None, "a pen is no finger");
    }

    #[test]
    fn new_canvas_press_requires_visible_pixels() {
        let area = Rect::from_min_max(Pos2::ZERO, egui::pos2(100., 200.));
        let clip = Rect::from_min_max(egui::pos2(-10., 10.), egui::pos2(120., 100.));
        assert!(press_in_canvas(area, clip, egui::pos2(50., 80.)));
        assert!(!press_in_canvas(area, clip, egui::pos2(50., 150.)));
        assert!(!press_in_canvas(area, clip, egui::pos2(110., 80.)));
    }

    #[test]
    fn click_zoom_levels_are_truncated_fractions() {
        let expected = [
            0.0078125,
            0.010406494140625,
            0.015625,
            0.0208282470703125,
            0.03125,
            0.041656494140625,
            0.0625,
            0.0833282470703125,
            0.125,
            0.166656494140625,
            0.25,
            0.3333282470703125,
            0.5,
            0.75,
            1.0,
            1.5,
            2.0,
            3.0,
            4.0,
            5.0,
            6.0,
            8.0,
            10.0,
            12.0,
            16.0,
            20.0,
            26.0,
            32.0,
        ];
        assert_eq!(CLICK_ZOOM_LEVELS.map(|v| f64::from(v) / 65536.0), expected);
    }

    #[test]
    fn transparent_view_tool_pick_has_no_move_target() {
        let doc = sumi_core::Document::new(16, 16, None).unwrap();
        let active = doc.layers[0].id;
        let empty = pos2(8., 8.);
        assert_eq!(App::move_target(&doc, empty, active, true), None);
        assert_eq!(App::move_target(&doc, empty, active, false), Some(active));
    }
}
