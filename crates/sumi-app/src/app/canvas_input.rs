//! Canvas pointer events and gesture dispatch.
//! Cursor-anchored zoom clicking adapted from GrazySAI paint-app/main.rs,
//! commit 0dece6f (MIT), see THIRD-PARTY-NOTICES.md.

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

/// winit's promoted mouse position is rounded to a display pixel, while
/// both tablet APIs can report subpixel positions. Unrelated mouse moves
/// (including moves while a pen is hovering nearby) stay in the stream.
fn promoted(event: &egui::Event, packet: PenPacket, pixels_per_point: f32) -> bool {
    use egui::{Event, PointerButton, TouchPhase};
    let pos = match event {
        Event::PointerMoved(pos) => pos,
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            ..
        } if (*pressed && packet.phase == PenPhase::Down)
            || (!pressed && packet.phase == PenPhase::Up) =>
        {
            pos
        }
        Event::Touch { pos, phase, .. }
            if matches!(
                (phase, packet.phase),
                (TouchPhase::Start, PenPhase::Down)
                    | (TouchPhase::Move, PenPhase::Move)
                    | (TouchPhase::End, PenPhase::Up)
                    | (TouchPhase::Cancel, PenPhase::Leave)
            ) =>
        {
            pos
        }
        Event::PointerGone => return matches!(packet.phase, PenPhase::Up | PenPhase::Leave),
        _ => return false,
    };
    (pos.to_vec2() * pixels_per_point - packet.pos.to_vec2())
        .abs()
        .max_elem()
        <= 2.0
}

fn press_in_canvas(area: Rect, clip: Rect, pos: Pos2) -> bool {
    area.intersect(clip).contains(pos)
}

impl App {
    /// Use the complete native packet sequence (including hover) in place
    /// of the primary pointer events synthesized from those same packets.
    /// Non-pen frames keep egui's mouse and touch stream.
    pub(super) fn brush_events(
        &self,
        ctx: &egui::Context,
        mut events: Vec<egui::Event>,
        wintab: bool,
    ) -> Vec<(egui::Event, Option<PenPacket>)> {
        use egui::{Event, PointerButton};
        if ctx.viewport_id() == egui::ViewportId::ROOT {
            let scale = ctx.pixels_per_point();
            events.retain(|event| !crate::ui::pen::legacy_mouse_echo(event, scale));
        }
        let packets = if wintab {
            self.tablet.frame_packets().to_vec()
        } else {
            crate::ui::pen::frame_packets(ctx)
        };
        if packets.is_empty() {
            return events.into_iter().map(|e| (e, None)).collect();
        }
        let modifiers = ctx.input(|i| i.modifiers);
        let zoom = ctx.pixels_per_point();
        let native = |mut packet: PenPacket| {
            // The decoder retains missing axes. A WinTab packet without
            // azimuth then gives -π/2; Windows Ink supplies zero azimuth.
            packet
                .tip_angle
                .get_or_insert(if wintab { -90.0 } else { 0.0 });
            let pos = (packet.pos.to_vec2() / zoom).to_pos2();
            let event = match packet.phase {
                PenPhase::Down | PenPhase::Up => Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: packet.phase == PenPhase::Down,
                    modifiers,
                },
                PenPhase::Hover | PenPhase::Move => Event::PointerMoved(pos),
                PenPhase::Leave => Event::PointerGone,
            };
            (event, Some(packet))
        };
        let mut consumed = 0;
        let mut out = Vec::new();
        for event in events {
            if matches!(event, Event::WindowFocused(false)) {
                out.extend(packets[consumed..].iter().copied().map(native));
                consumed = packets.len();
            }
            let matches = |p: &PenPacket| promoted(&event, *p, zoom);
            if let Some(i) = packets[consumed..].iter().position(matches) {
                let end = consumed + i + 1;
                out.extend(packets[consumed..end].iter().copied().map(native));
                consumed = end;
            } else if packets[..consumed].iter().any(matches) {
                // winit can emit Touch, PointerMoved and PointerButton for
                // one pen sample. The native sample has already been sent.
            } else {
                out.push((event, None));
            }
        }
        out.extend(packets[consumed..].iter().copied().map(native));
        out
    }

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
        let guide_menu =
            main_view && !self.busy() && !self.modal_open() && self.perspective_context(resp, area);
        if main_view {
            self.grids.pixels_per_point = ctx.pixels_per_point();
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
            self.canvas_gesture = None;
        }
        // a click that closed a menu does not paint
        if self.modal_open() || self.menu.is_open() || self.menu.swallowing(&ctx) {
            if (self.ver1_input.tail || self.ver1_input.native_stroke)
                && self.canvas_gesture == Some(viewport)
            {
                self.release_canvas_input(viewport);
            }
            return;
        }
        if !self.mcp_running()
            && main_view
            && self.canvas_gesture.is_none_or(|owner| owner == viewport)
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
        let tool_turn = plain && self.canvas_tool == Some(CanvasTool::Rotate);
        let tool_pan = plain && self.canvas_tool == Some(CanvasTool::Hand);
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

        if self.mcp_running() {
            return;
        }

        // Native windows have independent pointer streams. In particular, a
        // PointerGone from the main window must not end a floating-view stroke.
        if self.canvas_gesture.is_some_and(|owner| owner != viewport)
            || (!main_view && self.main_view_tool())
        {
            return;
        }
        let mut changed = false;
        // Only the main HWND owns a WinTab context. Floating canvases keep
        // their own Ink stream rather than borrowing the main window's pen.
        let wintab = main_view && self.tablet.active();
        if self.ver1_input.native_stroke
            && self.stroke.is_some()
            && self.ver1_input.wintab != wintab
        {
            self.release_canvas_input(viewport);
        }
        // Finish a contact that began through egui on the same event stream,
        // even if its first press installed the native observer mid-gesture.
        let events = if self.stroke.is_some() && self.ver1_input.touch_fallback {
            events.into_iter().map(|e| (e, None)).collect()
        } else {
            self.brush_events(&ctx, events, wintab)
        };
        // WinTab packets are polled once per frame and run ahead of the
        // pointer events: spread this frame's contact pressures over its
        // moves (a ramp, not one step per frame), and while a stroke is on
        // never drop to "no pen" (mouse pressure 1.0 would end it in a blob).
        let pressure_only = wintab && self.tablet.pressure_only();
        let pressures: Vec<f32> = if pressure_only {
            self.tablet.frame_pressures().to_vec()
        } else {
            Vec::new()
        };
        let moves = events
            .iter()
            .filter(|(e, _)| matches!(e, egui::Event::PointerMoved(_)))
            .count();
        let mut move_index = 0;
        if pressure_only {
            let ongoing = self.stroke.is_some().then_some(self.pen_force).flatten();
            self.pen_force = self.tablet.force().or(ongoing);
        }
        for (ev, packet) in &events {
            if self.modal_open() {
                break;
            }
            if self.stroke.is_some() && !self.ver1_input.native_stroke && packet.is_some() {
                continue;
            }
            if self.ver1_input.native_stroke
                && packet.is_none()
                && matches!(
                    ev,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerGone
                        | egui::Event::PointerButton {
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            ..
                        }
                )
            {
                continue;
            }
            if self.pen_packet.is_some() && packet.is_none() {
                self.pen_force = None;
            }
            self.pen_packet = *packet;
            if let Some(p) = packet {
                self.pen_force = Some(p.pressure);
            }
            let over = |pos: Pos2| {
                if packet.is_some() {
                    area.contains(pos) && ctx.layer_id_at(pos) == Some(resp.layer_id)
                } else {
                    resp.hovered()
                }
            };
            if self.ver1_input.tail
                && matches!(
                    ev,
                    egui::Event::PointerButton {
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        ..
                    }
                )
            {
                self.finish_stroke();
                self.canvas_gesture = None;
            }
            match ev {
                egui::Event::Touch {
                    id,
                    force,
                    phase,
                    pos,
                    ..
                } if resp.hovered() || self.canvas_gesture == Some(viewport) => {
                    // egui-winit synthesizes the button release at the last
                    // pointer position: a transform takes the lift-off point
                    if *phase == egui::TouchPhase::End
                        && self.transform.as_ref().is_some_and(|t| t.drag.is_some())
                    {
                        changed |= self.pointer_moved(area, *pos, mods);
                    }
                    if !wintab {
                        crate::ui::pen::observe_touch(id.0);
                        self.pen_force = match phase {
                            egui::TouchPhase::End | egui::TouchPhase::Cancel => None,
                            _ => force.map(|f| f.clamp(0.0, 1.0)).or(self.pen_force),
                        };
                    }
                    if *phase == egui::TouchPhase::Cancel {
                        self.release_canvas_input(viewport);
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                } if !space
                    && over(*pos)
                    && press_in_canvas(area, ui.clip_rect(), *pos)
                    && !self.busy() =>
                {
                    if packet.is_none()
                        && let Some(&first) = pressures.first()
                    {
                        self.pen_force = Some(first);
                    }
                    self.canvas_gesture = Some(viewport);
                    self.shortcut_canvas_drag_started();
                    changed |= self.press(area, *pos, self.canvas_modifiers(*modifiers), main_view);
                }
                // the right button picks a color (SAI)
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    ..
                } if !space
                    && resp.hovered()
                    && press_in_canvas(area, ui.clip_rect(), *pos)
                    && !self.busy() =>
                {
                    let c = self.view.to_canvas(area, *pos);
                    if guide_menu || (main_view && self.selected_symmetry_ruler().is_some()) {
                        continue;
                    }
                    // Right-clicking 旋转视图 resets the angle. With 放大视图
                    // or 抓手, it returns the view to its home position.
                    match self.canvas_tool {
                        Some(CanvasTool::Rotate) => {
                            self.view.set_angle(area, 0.0);
                            continue;
                        }
                        Some(CanvasTool::Zoom | CanvasTool::Hand) => {
                            self.reset_view_position();
                            continue;
                        }
                        _ => {}
                    }
                    // 修改线: the right button reads a line's settings (SAI)
                    if self.pen_active()
                        && self.pen.tool == pen::PenTool::Weight
                        && self.pen_read_line(c)
                    {
                        continue;
                    }
                    self.picking = true;
                    self.canvas_gesture = Some(viewport);
                    self.pick_at(c);
                }
                egui::Event::PointerButton {
                    button: egui::PointerButton::Secondary,
                    pressed: false,
                    ..
                } if self.canvas_gesture == Some(viewport) => self.picking = false,
                egui::Event::PointerMoved(pos)
                    if self.canvas_gesture == Some(viewport) || over(*pos) =>
                {
                    if packet.is_none() && !pressures.is_empty() && moves > 0 {
                        let i = ((move_index + 1) * pressures.len()).div_ceil(moves) - 1;
                        self.pen_force = Some(pressures[i.min(pressures.len() - 1)]);
                    }
                    move_index += 1;
                    if packet.is_some_and(|p| p.phase == PenPhase::Hover) {
                        self.canvas_hover(viewport, area, *pos);
                    }
                    changed |= self.pointer_moved(area, *pos, mods);
                }
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                } if self.canvas_gesture == Some(viewport) => {
                    self.drag_symmetry_ruler(
                        self.view.to_canvas(area, *pos),
                        self.canvas_modifiers(*modifiers).shift,
                    );
                    self.drag_perspective_ruler(
                        self.view.to_canvas(area, *pos),
                        self.canvas_modifiers(*modifiers).shift,
                    );
                    self.drag_grid(
                        self.view.to_canvas(area, *pos),
                        self.canvas_modifiers(*modifiers).shift,
                    );
                    if self.zoom_drag.is_some() {
                        self.update_zoom_drag(area, *pos);
                        self.finish_zoom(area);
                    }
                    if self.move_drag.is_some()
                        || self.transform.as_ref().is_some_and(|t| t.drag.is_some())
                        || self
                            .sel_drag
                            .as_ref()
                            .is_some_and(|d| d.shape != SelShape::Lasso)
                    {
                        self.pointer_moved(area, *pos, self.canvas_modifiers(*modifiers));
                    }
                    self.update_path_geometry(self.view.to_canvas(area, *pos));
                    self.drag_text(self.view.to_canvas(area, *pos));
                    self.drag_shape(
                        self.view.to_canvas(area, *pos),
                        self.canvas_modifiers(*modifiers),
                    );
                    self.drag_brush_size(area, *pos);
                    if self.stroke.is_some() && self.ver1_input.release() {
                        self.pen_force = Some(0.0);
                        changed |= self.extend_stroke(area, *pos);
                    } else {
                        self.release();
                    }
                    if pressure_only && packet.is_none() {
                        self.tablet.reset_sample();
                    }
                    self.pen_force = None;
                }
                egui::Event::PointerGone => {
                    if self.canvas_gesture == Some(viewport) {
                        self.release();
                        self.pen_force = None;
                    }
                    self.ver1_input.configure(None);
                }
                egui::Event::WindowFocused(false) => {
                    self.release_canvas_input(viewport);
                }
                _ => {}
            }
        }
        if self.pen_packet.take().is_some() {
            self.pen_force = None;
        }
        if let Some(d) = self.sel_drag.as_mut()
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

    /// Closing or losing the owning window cannot leave a captured drag behind.
    pub(super) fn release_canvas_input(&mut self, viewport: egui::ViewportId) {
        if self.canvas_gesture.is_none_or(|owner| owner == viewport) {
            self.ver1_input.configure(None);
        }
        if viewport == egui::ViewportId::ROOT {
            self.tablet.reset_sample();
        }
        if self.canvas_gesture == Some(viewport) {
            self.release();
            self.sel_drag = None;
            self.pen_force = None;
            self.canvas_gesture = None;
        }
    }

    /// The primary button went down on the canvas.
    fn press(&mut self, area: Rect, pos: Pos2, m: Modifiers, main_view: bool) -> bool {
        self.follow_pen_end();
        if (m.command || m.ctrl)
            && m.alt
            && self.canvas_tool.is_none()
            && self.selected_grid().is_none()
            && !self.pen_active()
        {
            self.begin_brush_size_drag(area, pos);
            return false;
        }
        let c = self.view.to_canvas(area, pos);
        // lasso in click mode: add a corner, or close on the first one
        if let Some(d) = self.sel_drag.as_mut()
            && d.polygon
        {
            let first = self.view.to_screen(area, d.points[0]);
            if d.points.len() >= 3 && first.distance(pos) <= 6.0 {
                self.finish_selection();
            } else {
                d.points.push(c);
                d.pressed = true;
            }
            return false;
        }
        if let Some(t) = self.transform.as_mut() {
            let pixel_deform = m.command
                && self
                    .editor
                    .document()
                    .layer(t.layer)
                    .is_ok_and(|l| l.linework.is_none());
            let h = t.grab(c, HANDLE_RADIUS / self.view.zoom, pixel_deform);
            if h != crate::xform::Handle::Inactive {
                t.drag = Some((h, c));
            }
            return false;
        }
        if main_view && self.grab_symmetry_ruler(area, pos, m) {
            return false;
        }
        if self.selected_perspective_ruler().is_some() && (m.ctrl || m.command || m.alt) {
            if main_view {
                self.grab_perspective_ruler(area, pos, m.alt);
            }
            return false;
        }
        if self.selected_grid().is_some() && (m.ctrl || m.command || m.alt || m.shift) {
            if main_view {
                self.grab_grid(area, pos, m);
            }
            return false;
        }
        if self.canvas_tool == Some(CanvasTool::Text) {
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
            self.guide_drag = Some(g);
            return false;
        }
        // a pen layer: its own tools (Alt+click still picks a color while
        // drawing lines)
        if self.pen_active() {
            let lines = matches!(
                self.pen.tool,
                pen::PenTool::Pen | pen::PenTool::Curve | pen::PenTool::Polyline
            );
            if m.alt && !m.shift && !m.command && !m.ctrl && lines && self.ui_cfg.alt_pick {
                self.picking = true;
                self.pick_at(c);
                return false;
            }
            return self.pen_press(area, pos, m);
        }
        if self.canvas_tool == Some(CanvasTool::Shape) {
            self.begin_shape(c, m);
            return false;
        }
        let ctrl = m.command || m.ctrl;
        if matches!(
            self.canvas_tool,
            Some(CanvasTool::Zoom | CanvasTool::Rotate | CanvasTool::Hand)
        ) {
            let g = self.tool_gestures;
            // The zoom, rotate and hand tools share the
            // usual Ctrl and Ctrl+Shift left-button gestures for moving
            // or picking a layer.
            if ctrl {
                if !m.alt {
                    self.begin_move(c, m.shift || g.ctrl_pick);
                }
                // Ctrl+Alt belongs to selection-mask movement in SAI.
                return false;
            }
            // Shift (and, for the view tools, Alt) slots are empty; the bare
            // rotate/hand drag is handled with the other view gestures.
            if m.shift || self.canvas_tool != Some(CanvasTool::Zoom) {
                return false;
            }
            let click = match (g.zoom_click, m.alt) {
                (ClickZoom::In, true) => ClickZoom::Out,
                (ClickZoom::Out, true) => ClickZoom::In,
                (mode, _) => mode,
            };
            // Check the box-zoom switches after applying Alt to the click direction, as in SAI 2.
            let mode = if g.zoom_drag == DragZoom::Box
                && ((click == ClickZoom::In && !g.box_in)
                    || (click == ClickZoom::Out && !g.box_out))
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
            return false;
        }
        let marquee = self.canvas_tool == Some(CanvasTool::Rect);
        let moving = self.canvas_tool == Some(CanvasTool::Move);
        let g = self.tool_gestures;
        let pick = !m.alt
            && ((moving && ((ctrl && g.ctrl_pick) || (!ctrl && g.pick_plain)))
                || (marquee && ctrl && g.marquee_pick));
        if pick {
            self.begin_move(c, true);
            return false;
        }
        if marquee
            && g.marquee_cut
            && !ctrl
            && !m.shift
            && !m.alt
            && self
                .editor
                .document()
                .selection()
                .get(c.x.floor() as i32, c.y.floor() as i32)
                > 0.0
        {
            self.begin_move(c, false);
            return false;
        }
        // Ctrl+drag moves with any tool (SAI)
        if ctrl && !m.alt {
            self.begin_move(c, false);
            return false;
        }
        // Alt+click picks a color with the brushes (SAI)
        if m.alt && self.alt_picks() && self.ui_cfg.alt_pick {
            self.picking = true;
            self.pick_at(c);
            return false;
        }
        let combine = Combine::from_modifiers(m.shift, m.alt);
        match self.canvas_tool {
            Some(
                CanvasTool::Shape
                | CanvasTool::Text
                | CanvasTool::Zoom
                | CanvasTool::Rotate
                | CanvasTool::Hand,
            ) => false,
            Some(CanvasTool::Move) => {
                if g.cut_plain {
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
                self.sel_drag = Some(SelDrag::new(shape, c, combine));
                false
            }
            Some(CanvasTool::Lasso) => {
                let mut drag = SelDrag::new(SelShape::Lasso, c, combine);
                drag.polygon = self.tool_gestures.lasso_mode == tools_store::LassoMode::Polygon;
                self.sel_drag = Some(drag);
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
                self.picking = self.tool_gestures.picker_drag;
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
            .last_stroke_end
            .filter(|(l, _)| *l == self.active_layer)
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
        self.last_stroke_end = Some((layer, to));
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
        if self.picking {
            self.pick_at(c);
            return false;
        }
        if self.drag_symmetry_ruler(c, m.shift)
            || self.drag_perspective_ruler(c, m.shift)
            || self.drag_grid(c, m.shift)
        {
            return false;
        }
        if self.stroke.is_some() {
            return self.extend_stroke(area, pos);
        }
        if self.pen_dragging() {
            return self.pen_moved(area, pos, m);
        }
        if self.guide_drag.is_some() {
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
        if let Some(d) = self.sel_drag.as_mut() {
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
        if let Some(d) = self.move_drag.as_mut() {
            let delta = c - d.start;
            self.move_started |=
                (pos - self.view.to_screen(area, d.start)).abs().max_elem() >= self.move_threshold;
            if self.move_started {
                d.offset = (delta.x.round() as i32, delta.y.round() as i32);
            }
            return false;
        }
        if let Some(t) = self.transform.as_mut()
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
        self.picking = false;
        self.pen_release();
        self.guide_drag = None;
        self.grids.drag = None;
        self.release_gradient();
        self.finish_shape();
        self.text_drag = None;
        if self.stroke.is_some() {
            self.finish_stroke();
        }
        if let Some(d) = self.sel_drag.as_mut()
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
        if self.move_drag.is_some() {
            self.finish_move();
        }
        if let Some(t) = self.transform.as_mut() {
            t.drag = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, pos2};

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

    #[test]
    fn pen_hover_leaves_independent_mouse_events_available() {
        let hover = PenPacket {
            pos: pos2(200.5, 100.2),
            pressure: 0.0,
            tip_angle: None,
            phase: PenPhase::Hover,
            eraser: false,
        };
        let here = pos2(100., 50.);
        let click = Event::PointerButton {
            pos: here,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        };
        assert!(promoted(&Event::PointerMoved(here), hover, 2.0));
        assert!(!promoted(&Event::PointerMoved(pos2(130., 40.)), hover, 2.0));
        assert!(!promoted(&click, hover, 2.0));
        assert!(promoted(
            &click,
            PenPacket {
                phase: PenPhase::Down,
                ..hover
            },
            2.0
        ));
        assert!(!promoted(&Event::PointerGone, hover, 2.0));
    }
}
