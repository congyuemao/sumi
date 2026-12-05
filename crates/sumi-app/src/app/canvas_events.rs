//! The input layer of the canvas: tablet packets and egui's pointer events
//! become one sequence of [`CanvasEvent`]s, each with its pen pressure in
//! `doc.pen_force`. Nothing here knows about tools: `canvas_input` hands
//! the events on to the view and the current tool.

use super::*;
use crate::tablet::{PenPacket, PenPhase};

/// One canvas input, once the duplicate halves of a pen sample are gone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CanvasEvent {
    /// A touch or pen contact reported through egui (Windows Ink).
    Touch {
        id: egui::TouchId,
        force: Option<f32>,
        phase: egui::TouchPhase,
        pos: Pos2,
    },
    /// The primary button or the pen tip went down; `mods` as egui gave them.
    Press {
        pos: Pos2,
        mods: Modifiers,
    },
    /// The primary button or the pen tip came up.
    Release {
        pos: Pos2,
        mods: Modifiers,
    },
    SecondaryPress {
        pos: Pos2,
    },
    SecondaryRelease,
    /// The pointer, or a hovering or touching pen, moved.
    Move {
        pos: Pos2,
    },
    /// The pointer or the pen left the window.
    Gone,
    FocusLost,
}

impl CanvasEvent {
    /// What an egui event means on the canvas; `None` for everything else
    /// (keys, text, the middle button...).
    pub(super) fn from_egui(event: &egui::Event) -> Option<Self> {
        use egui::{Event, PointerButton};
        Some(match *event {
            Event::Touch {
                id,
                force,
                phase,
                pos,
                ..
            } => Self::Touch {
                id,
                force,
                phase,
                pos,
            },
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            } => {
                if pressed {
                    Self::Press {
                        pos,
                        mods: modifiers,
                    }
                } else {
                    Self::Release {
                        pos,
                        mods: modifiers,
                    }
                }
            }
            Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                ..
            } => {
                if pressed {
                    Self::SecondaryPress { pos }
                } else {
                    Self::SecondaryRelease
                }
            }
            Event::PointerMoved(pos) => Self::Move { pos },
            Event::PointerGone => Self::Gone,
            Event::WindowFocused(false) => Self::FocusLost,
            _ => return None,
        })
    }
}

/// The pen state one frame's events share.
pub(super) struct PenFrame {
    /// Only the main window owns a WinTab context.
    pub wintab: bool,
    /// WinTab supplies pressure only; positions come from the mouse events.
    pub pressure_only: bool,
    /// This frame's WinTab pressures, oldest first (pressure-only mode).
    pressures: Vec<f32>,
    /// Pointer moves among this frame's events.
    moves: usize,
    /// Moves that went to the canvas so far.
    move_index: usize,
}

impl PenFrame {
    /// The pressure of a press without a packet: the frame's first sample.
    pub(super) fn press_pressure(&self, packet: Option<PenPacket>) -> Option<f32> {
        packet.is_none().then(|| self.pressures.first().copied())?
    }

    /// The pressure of the next canvas move without a packet. WinTab
    /// packets are polled once per frame and run ahead of the pointer
    /// events, so the frame's samples are spread over its moves (a ramp,
    /// not one step per frame).
    pub(super) fn move_pressure(&mut self, packet: Option<PenPacket>) -> Option<f32> {
        let n = self.pressures.len();
        let pressure = (packet.is_none() && n > 0 && self.moves > 0).then(|| {
            let i = ((self.move_index + 1) * n).div_ceil(self.moves) - 1;
            self.pressures[i.min(n - 1)]
        });
        self.move_index += 1;
        pressure
    }
}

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

    /// Merges this frame's tablet packets into the canvas view's events and
    /// sets up the frame's pressure. A Ver.1 stroke whose pen backend
    /// changed under it ends here.
    pub(super) fn pen_frame(
        &mut self,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        main_view: bool,
        viewport: egui::ViewportId,
    ) -> (Vec<(egui::Event, Option<PenPacket>)>, PenFrame) {
        // Only the main HWND owns a WinTab context. Floating canvases keep
        // their own Ink stream rather than borrowing the main window's pen.
        let wintab = main_view && self.tablet.active();
        if self.ver1_input.native_stroke
            && self.doc.drag.stroke().is_some()
            && self.ver1_input.wintab != wintab
        {
            self.release_canvas_input(viewport);
        }
        // Finish a contact that began through egui on the same event stream,
        // even if its first press installed the native observer mid-gesture.
        let events = if self.doc.drag.stroke().is_some() && self.ver1_input.touch_fallback {
            events.into_iter().map(|e| (e, None)).collect()
        } else {
            self.brush_events(ctx, events, wintab)
        };
        // While a stroke is on, never drop to "no pen" (mouse pressure 1.0
        // would end it in a blob).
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
        if pressure_only {
            let ongoing = self
                .doc
                .drag
                .stroke()
                .is_some()
                .then_some(self.doc.pen_force)
                .flatten();
            self.doc.pen_force = self.tablet.force().or(ongoing);
        }
        let frame = PenFrame {
            wintab,
            pressure_only,
            pressures,
            moves,
            move_index: 0,
        };
        (events, frame)
    }

    /// One event through the input layer: drops the mouse half of a native
    /// stroke and the native half of an egui stroke, and keeps the current
    /// packet's pressure in `pen_force`. `None` for an event the canvas
    /// does not take.
    pub(super) fn canvas_event(
        &mut self,
        ev: &egui::Event,
        packet: Option<PenPacket>,
    ) -> Option<CanvasEvent> {
        if self.doc.drag.stroke().is_some() && !self.ver1_input.native_stroke && packet.is_some() {
            return None;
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
            return None;
        }
        if self.pen_packet.is_some() && packet.is_none() {
            self.doc.pen_force = None;
        }
        self.pen_packet = packet;
        if let Some(p) = packet {
            self.doc.pen_force = Some(p.pressure);
        }
        CanvasEvent::from_egui(ev)
    }

    /// After the frame's events: a pen packet does not outlive its frame.
    pub(super) fn end_pen_frame(&mut self) {
        if self.pen_packet.take().is_some() {
            self.doc.pen_force = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, pos2};

    fn frame(pressures: &[f32], moves: usize) -> PenFrame {
        PenFrame {
            wintab: true,
            pressure_only: true,
            pressures: pressures.to_vec(),
            moves,
            move_index: 0,
        }
    }

    #[test]
    fn wintab_pressures_are_spread_over_the_moves() {
        let mut f = frame(&[0.2, 0.4, 0.6, 0.8], 2);
        assert_eq!(f.press_pressure(None), Some(0.2));
        assert_eq!(f.move_pressure(None), Some(0.4));
        assert_eq!(f.move_pressure(None), Some(0.8));
        // more moves than samples: each sample serves several moves
        let mut f = frame(&[0.5, 1.0], 4);
        let ramp: Vec<_> = (0..4).map(|_| f.move_pressure(None)).collect();
        assert_eq!(ramp, [Some(0.5), Some(0.5), Some(1.0), Some(1.0)]);
        // a move past the counted ones keeps the last sample
        assert_eq!(f.move_pressure(None), Some(1.0));
    }

    #[test]
    fn packets_and_empty_frames_bring_their_own_pressure() {
        let packet = PenPacket {
            pos: pos2(1., 1.),
            pressure: 0.3,
            tip_angle: None,
            phase: PenPhase::Move,
            eraser: false,
        };
        let mut f = frame(&[0.2, 0.4], 2);
        assert_eq!(f.press_pressure(Some(packet)), None);
        assert_eq!(f.move_pressure(Some(packet)), None);
        // the packet's move still counts: the next one is the second
        assert_eq!(f.move_pressure(None), Some(0.4));
        let mut empty = frame(&[], 3);
        assert_eq!(empty.press_pressure(None), None);
        assert_eq!(empty.move_pressure(None), None);
    }

    #[test]
    fn egui_events_are_named_for_the_canvas() {
        let at = pos2(3., 4.);
        let button = |button, pressed| Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Modifiers::SHIFT,
        };
        let name = CanvasEvent::from_egui;
        let mods = Modifiers::SHIFT;
        assert_eq!(
            name(&button(PointerButton::Primary, true)),
            Some(CanvasEvent::Press { pos: at, mods })
        );
        assert_eq!(
            name(&button(PointerButton::Primary, false)),
            Some(CanvasEvent::Release { pos: at, mods })
        );
        assert_eq!(
            name(&button(PointerButton::Secondary, true)),
            Some(CanvasEvent::SecondaryPress { pos: at })
        );
        assert_eq!(
            name(&button(PointerButton::Secondary, false)),
            Some(CanvasEvent::SecondaryRelease)
        );
        assert_eq!(name(&button(PointerButton::Middle, true)), None);
        assert_eq!(
            name(&Event::PointerMoved(at)),
            Some(CanvasEvent::Move { pos: at })
        );
        assert_eq!(name(&Event::PointerGone), Some(CanvasEvent::Gone));
        assert_eq!(
            name(&Event::WindowFocused(false)),
            Some(CanvasEvent::FocusLost)
        );
        assert_eq!(name(&Event::WindowFocused(true)), None);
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
