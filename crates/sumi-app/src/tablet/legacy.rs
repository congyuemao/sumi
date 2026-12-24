//! Ver.1 owns its WinTab context on a separate window thread. The driver does
//! not move the system cursor in this context; mapped packets do that once.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GA_ROOT, GetAncestor, GetCursorPos,
    GetForegroundWindow, GetSystemMetrics, MSG, PM_REMOVE, PeekMessageW, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, TranslateMessage,
    WS_EX_NOPARENTNOTIFY, WS_POPUP, WindowFromPoint,
};

use super::{
    Api, Coordinates, HWND, Native, POINT, Packet, PacketSource, PressureRange, client_position,
};
use crate::i18n::tr;
use crate::tablet::{TPS_PROXIMITY, TPS_QUEUE_ERR, TabletError};

enum Request {
    Enable(bool, Sender<Result<(), TabletError>>),
    Read(Sender<Result<Vec<Packet>, TabletError>>),
    Stop,
}

pub(super) struct Worker {
    requests: Sender<Request>,
    thread: Option<JoinHandle<()>>,
    range: PressureRange,
}

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: this guard owns the worker's HWND and drops on its creating thread.
        unsafe { DestroyWindow(self.0) };
    }
}

impl Worker {
    pub(super) fn open(main: HWND, coordinates: Coordinates) -> Result<Self, TabletError> {
        let (requests, receiver) = mpsc::channel();
        let (ready, initialized) = mpsc::channel();
        let main = main as usize;
        let thread = thread::Builder::new()
            .name("sumi-wintab".into())
            .spawn(move || {
                // A hidden top-level system class supplies a real message queue.
                // It is created and destroyed on the context's own thread.
                // SAFETY: STATIC is a terminated system class name; the unused
                // title, owner, menu and application data are all nullable.
                let hwnd = unsafe {
                    CreateWindowExW(
                        WS_EX_NOPARENTNOTIFY,
                        windows_sys::core::w!("STATIC"),
                        std::ptr::null(),
                        WS_POPUP,
                        0,
                        0,
                        0,
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null(),
                    )
                };
                if hwnd.is_null() {
                    let _ = ready.send(Err(TabletError::Message(|| {
                        tr("无法创建 WinTab Ver.1 输入窗口")
                    })));
                    return;
                }
                let _window = Window(hwnd);
                match Api::load().and_then(|api| Native::open_api(api, hwnd, main as HWND, true)) {
                    Ok(native) => {
                        if ready.send(Ok(native.range)).is_ok() {
                            Controller::new(coordinates).run(native, receiver);
                        }
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })
            .map_err(|e| TabletError::System(e.to_string()))?;
        let range = initialized
            .recv()
            .map_err(|e| TabletError::System(e.to_string()))??;
        Ok(Self {
            requests,
            thread: Some(thread),
            range,
        })
    }
}

impl PacketSource for Worker {
    fn range(&self) -> PressureRange {
        self.range
    }

    fn packets(&mut self) -> Result<Vec<Packet>, TabletError> {
        let (send, receive) = mpsc::channel();
        self.requests
            .send(Request::Read(send))
            .map_err(|e| TabletError::System(e.to_string()))?;
        receive
            .recv()
            .map_err(|e| TabletError::System(e.to_string()))?
    }

    fn enable(&mut self, enabled: bool) -> Result<(), TabletError> {
        let (send, receive) = mpsc::channel();
        self.requests
            .send(Request::Enable(enabled, send))
            .map_err(|e| TabletError::System(e.to_string()))?;
        receive
            .recv()
            .map_err(|e| TabletError::System(e.to_string()))?
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct RelativeAnchor {
    tablet: [f64; 2],
    cursor: [f64; 2],
}

impl RelativeAnchor {
    fn map(&self, screen: [f64; 2], percent: u16) -> [f64; 2] {
        let scale = f64::from(percent.clamp(20, 200)) / 100.0;
        std::array::from_fn(|i| self.cursor[i] + (screen[i] - self.tablet[i]) * scale)
    }
}

// Use the driver's mapping for barrel buttons and double clicks, as in SAI 2.
// Pressure signals tip contact even when button 0 is absent.
fn button_state(pressure: f32, pressed: u32, map: &[u8; 32]) -> (u8, u8) {
    let mut buttons = u8::from(pressure > 0.0);
    let mut double = 0;
    for index in [1, 2] {
        if pressed & (1 << index) == 0 {
            continue;
        }
        let action = map[index];
        let mask = match action {
            1 | 2 => 1,
            4 | 5 => 2,
            7 | 8 => 4,
            _ => 0,
        };
        buttons |= mask;
        if matches!(action, 2 | 5 | 8) {
            double |= mask;
        }
    }
    (buttons, double)
}

struct Controller {
    coordinates: Coordinates,
    anchor: Option<RelativeAnchor>,
    reanchor_after: Option<Instant>,
    buttons: u8,
    left_from_tip: bool,
    last: Option<Packet>,
    pending: Vec<Packet>,
}

impl Controller {
    fn new(coordinates: Coordinates) -> Self {
        Self {
            coordinates,
            anchor: None,
            reanchor_after: None,
            buttons: 0,
            left_from_tip: false,
            last: None,
            pending: Vec::new(),
        }
    }

    fn reset_proximity(&mut self) {
        self.anchor = None;
        self.reanchor_after = Some(Instant::now() + Duration::from_millis(100));
        if let Some(mut last) = self.last.take() {
            last.status |= TPS_PROXIMITY;
            last.pressure = 0;
            last.buttons = 0;
            self.pending.push(last);
        }
        self.release_buttons();
    }

    fn release_buttons(&mut self) {
        if self.buttons != 0
            && send_mouse([0, 0], button_edges(self.buttons, 0), self.left_from_tip).is_ok()
        {
            self.buttons = 0;
            self.left_from_tip = false;
        }
    }

    fn move_buttons(
        &mut self,
        absolute: [i32; 2],
        flags: u32,
        buttons: u8,
        tip: bool,
    ) -> Result<(), TabletError> {
        let edges = button_edges(self.buttons, buttons);
        let left_changed = (self.buttons ^ buttons) & 1 != 0;
        let left_down = buttons & 1 != 0;
        let promoted = !left_changed || if left_down { tip } else { self.left_from_tip };
        if promoted {
            send_mouse(absolute, flags | edges, true)?;
        } else {
            // The move duplicates a pen packet, but a mapped barrel click
            // has no counterpart in the pen contact stream.
            send_mouse(absolute, flags, true)?;
            send_mouse([0, 0], edges, false)?;
        }
        if left_changed {
            self.left_from_tip = left_down && tip;
        }
        self.buttons = buttons;
        Ok(())
    }

    fn run(mut self, mut native: Native, requests: Receiver<Request>) {
        let mut enabled = false;
        let mut failure = None;
        loop {
            let request = if enabled {
                match requests.recv_timeout(Duration::from_millis(4)) {
                    Ok(request) => Some(request),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match requests.recv() {
                    Ok(request) => Some(request),
                    Err(_) => break,
                }
            };
            // Apply a focus loss before reading or forwarding any queued packets.
            if let Some(Request::Enable(value, reply)) = request {
                self.drain_stale();
                self.reset_proximity();
                self.pending.clear();
                self.reanchor_after = None;
                let result = native.enable(value);
                enabled = result.is_ok() && value;
                let _ = reply.send(result);
                continue;
            }
            if matches!(request, Some(Request::Stop)) {
                break;
            }
            if enabled && failure.is_none() {
                failure = self.pump(&mut native).err();
                if failure.is_some() {
                    self.release_buttons();
                }
            }
            if let Some(Request::Read(reply)) = request {
                let result = match &failure {
                    Some(error) => Err(error.clone()),
                    None => Ok(std::mem::take(&mut self.pending)),
                };
                let _ = reply.send(result);
            }
        }
        self.release_buttons();
    }

    fn drain_stale(&self) {
        let mut message = MSG::default();
        // SAFETY: the writable MSG belongs to this thread; NULL selects its queue.
        while unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            // SAFETY: dispatch only the actual dequeued message on the owner thread.
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    fn pump(&mut self, native: &mut Native) -> Result<(), TabletError> {
        let mut message = MSG::default();
        let origin = native.client_origin()?;
        // SAFETY: this query takes no parameters; the handle is compared only.
        if unsafe { GetForegroundWindow() } != native.main {
            self.reset_proximity();
        }
        // SAFETY: message is writable and NULL selects the worker thread's queue.
        while unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            if message.message == native.msg_base
                && message.lParam as usize == native.context as usize
            {
                let mut words = [0u32; 9];
                // SAFETY: the context matches this message. Nine writable words fit
                // either checked packet mask (six or nine fields).
                if unsafe {
                    (native.api.packet)(
                        native.context,
                        message.wParam as u32,
                        words.as_mut_ptr().cast(),
                    )
                } != 0
                    // SAFETY: handle comparison only; no pointers are dereferenced.
                    && unsafe { GetForegroundWindow() } == native.main
                {
                    let (packet, screen) = native.decode(&words);
                    if packet.status & TPS_PROXIMITY != 0 {
                        self.reset_proximity();
                    } else {
                        if packet.status & TPS_QUEUE_ERR != 0 {
                            self.release_buttons();
                        }
                        self.forward(native, packet, screen, origin)?;
                    }
                }
            } else if message.message == native.msg_base + 5 {
                // WT_PROXIMITY
                if message.lParam & 0xffff == 0 {
                    self.reset_proximity();
                } else {
                    self.reanchor_after = None;
                }
            } else if message.message == native.msg_base + 4 {
                // WT_CTXOVERLAP
                self.reset_proximity();
                native.refresh_mapping()?;
            } else {
                // SAFETY: the OS produced the MSG being dispatched on its own thread.
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            self.limit_pending();
        }
        Ok(())
    }

    /// Keep the list bounded while the window does not ask for it (about 20
    /// seconds of pen input in 4096 packets: the window is busy saving, or
    /// stuck). The newest samples stay. The gap is reported the way the
    /// driver reports its own full queue: `Tablet::poll` then ends the stroke
    /// that was open instead of drawing a line across it. This used to be an
    /// error, and an error switches to Windows Ink until the setting is
    /// changed.
    fn limit_pending(&mut self) {
        const MOST: usize = 4096;
        const KEEP: usize = 1024;
        if self.pending.len() > MOST {
            self.pending.drain(..self.pending.len() - KEEP);
            self.pending[0].status |= TPS_QUEUE_ERR;
        }
    }

    fn forward(
        &mut self,
        native: &Native,
        mut packet: Packet,
        mut screen: [f64; 2],
        origin: POINT,
    ) -> Result<(), TabletError> {
        if self.coordinates.relative {
            if self.anchor.is_none() {
                if self
                    .reanchor_after
                    .is_some_and(|time| Instant::now() < time)
                {
                    return Ok(());
                }
                let mut cursor = POINT::default();
                // SAFETY: cursor is a writable POINT, read only on success.
                if unsafe { GetCursorPos(&mut cursor) } == 0 {
                    return Err(TabletError::Message(|| tr("无法取得相对模式的光标起点")));
                }
                self.anchor = Some(RelativeAnchor {
                    tablet: screen,
                    cursor: [f64::from(cursor.x), f64::from(cursor.y)],
                });
            }
            if let Some(anchor) = &self.anchor {
                screen = anchor.map(screen, self.coordinates.speed);
            }
        }
        // SAFETY: GetSystemMetrics receives integer virtual-screen metric indices.
        let desktop = unsafe {
            [
                (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_CXVIRTUALSCREEN),
                ),
                (
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN),
                ),
            ]
        };
        if desktop.iter().any(|(_, extent)| *extent <= 0) {
            return Err(TabletError::Message(|| tr("无法取得虚拟桌面坐标范围")));
        }
        let absolute = std::array::from_fn(|i| {
            let (start, extent) = desktop[i];
            let delta = screen[i] - f64::from(start);
            screen[i] = f64::from(start) + delta.clamp(0.0, f64::from(extent - 1));
            (delta * 65536.0 / f64::from(extent)).clamp(0.0, 65535.0) as i32
        });
        let (_, _, map) = native.cursor.as_ref().expect("decoded packet has a cursor");
        let pressure =
            (native.range.scale(packet.pressure) - self.coordinates.min_pressure).max(0.0);
        let (barrel_buttons, double) = button_state(0.0, packet.buttons, map);
        let tip = pressure > 0.0;
        let mut buttons = barrel_buttons | u8::from(tip);
        let target = POINT {
            x: screen[0].round() as i32,
            y: screen[1].round() as i32,
        };
        // Dragging may continue outside the client. A packet there can
        // release our drag, but must never initiate a click on another app.
        // SAFETY: target is passed by value; NULL from either API compares unequal.
        let inside = unsafe { GetAncestor(WindowFromPoint(target), GA_ROOT) } == native.main;
        if !inside {
            buttons &= self.buttons;
        }
        let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        let newly_double = double & buttons & !self.buttons;
        if newly_double != 0 && self.buttons == 0 {
            self.move_buttons(absolute, flags, newly_double, false)?;
            self.move_buttons(absolute, flags, 0, false)?;
        }
        if inside || self.buttons != 0 {
            self.move_buttons(absolute, flags, buttons, tip && barrel_buttons & 1 == 0)?;
        }
        packet.client_pos = Some(client_position(screen, origin));
        self.last = Some(packet);
        self.pending.push(packet);
        Ok(())
    }
}

fn button_edges(old: u8, new: u8) -> u32 {
    let mut pairs = [
        (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    ];
    // SAFETY: SM_SWAPBUTTON is an integer metric index.
    if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        pairs.swap(0, 1);
    }
    let mut flags = 0;
    for (index, (down, up)) in pairs.into_iter().enumerate() {
        let mask = 1 << index;
        if (old ^ new) & mask != 0 {
            flags |= if new & mask != 0 { down } else { up };
        }
    }
    flags
}

fn send_mouse([dx, dy]: [i32; 2], flags: u32, promoted: bool) -> Result<(), TabletError> {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                dwFlags: flags,
                dwExtraInfo: if promoted {
                    crate::tablet::LEGACY_MOUSE_TAG
                } else {
                    0
                },
                ..Default::default()
            },
        },
    };
    // SAFETY: the array contains one INPUT with a matching MOUSEINPUT union tag.
    if unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) } == 1 {
        Ok(())
    } else {
        Err(TabletError::Message(|| {
            tr("WinTab Ver.1 无法发送系统指针事件")
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_motion_is_anchored_and_scaled_once() {
        let anchor = RelativeAnchor {
            tablet: [1000.5, 80.0],
            cursor: [-300.0, 400.0],
        };
        assert_eq!(anchor.map(anchor.tablet, 200), anchor.cursor);
        for (speed, expected) in [
            (0, [-298.0, 399.0]),
            (100, [-290.0, 395.0]),
            (200, [-280.0, 390.0]),
            (250, [-280.0, 390.0]),
        ] {
            assert_eq!(anchor.map([1010.5, 75.0], speed), expected);
        }
    }

    #[test]
    fn legacy_tip_and_barrel_buttons_follow_the_cursor_map() {
        let mut map = [0; 32];
        map[1] = 5;
        map[2] = 7;
        assert_eq!(button_state(0.5, 0, &map), (1, 0));
        assert_eq!(button_state(0.0, 2, &map), (2, 2));
        assert_eq!(button_state(0.0, 4, &map), (4, 0));
        assert_eq!(button_state(0.5, 6, &map), (7, 2));
        assert_eq!(button_state(0.0, 1, &map), (0, 0));
    }

    /// UC-14: a long stall of the window must not cost the user the tablet.
    #[test]
    fn a_window_that_does_not_read_loses_old_packets_not_the_tablet() {
        let mut controller = Controller::new(Coordinates::default());
        for i in 0..5000u32 {
            controller.pending.push(Packet {
                pressure: 600,
                buttons: 1,
                client_pos: Some(eframe::egui::pos2(i as f32, 0.0)),
                ..Default::default()
            });
            controller.limit_pending();
        }
        let packets = controller.pending;
        assert!(packets.len() <= 4096);
        assert_eq!(packets.last().unwrap().client_pos.unwrap().x, 4999.0);
        let breaks: Vec<_> = packets
            .iter()
            .enumerate()
            .filter(|(_, p)| p.status & TPS_QUEUE_ERR != 0)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(breaks, [0]);
        // the stroke before the gap ends, a new one begins after it
        let mut tablet = crate::tablet::Tablet::default();
        tablet.fake(packets);
        assert_eq!(
            tablet.polled_phases()[..3],
            [
                crate::tablet::PenPhase::Leave,
                crate::tablet::PenPhase::Down,
                crate::tablet::PenPhase::Move
            ]
        );
    }
}
