//! Per-packet Windows Ink input. The native subclass observes the pen before
//! winit translates contact into touch and mouse events and discards hover.

use crate::tablet::PenPacket;
use eframe::egui;

/// SAI 2 derives the pen's azimuth from its tilt. Barrel rotation is
/// independent. A missing tilt axis defaults to zero if the other is present.
#[cfg(any(windows, test))]
fn azimuth(tilt_x: Option<i32>, tilt_y: Option<i32>) -> Option<f32> {
    if tilt_x.is_none() && tilt_y.is_none() {
        return None;
    }
    let (sx, cx) = f64::from(tilt_x.unwrap_or(0)).to_radians().sin_cos();
    let (sy, cy) = f64::from(tilt_y.unwrap_or(0)).to_radians().sin_cos();
    let y = if cy.abs() >= 1e-6 { sy / cy * cx } else { sy };
    Some(y.atan2(sx).to_degrees() as f32)
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::tablet::PenPhase;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::ScreenToClient,
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::Pointer::*,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    };

    static MAIN: AtomicUsize = AtomicUsize::new(0);
    static ERASER: AtomicBool = AtomicBool::new(false);
    type WindowPackets = Vec<(usize, PenPacket)>;
    type MouseEchoes = Vec<(egui::Pos2, Option<bool>)>;
    thread_local! {
        static PENDING: RefCell<WindowPackets> = const { RefCell::new(Vec::new()) };
        static FRAME: RefCell<WindowPackets> = const { RefCell::new(Vec::new()) };
        static LAST: RefCell<HashMap<(usize, u32), PenPacket>> = RefCell::new(HashMap::new());
        static PENDING_MOUSE: RefCell<MouseEchoes> = const { RefCell::new(Vec::new()) };
        static FRAME_MOUSE: RefCell<MouseEchoes> = const { RefCell::new(Vec::new()) };
    }

    pub fn begin_frame() {
        PENDING_MOUSE.with_borrow_mut(|pending| {
            FRAME_MOUSE.with_borrow_mut(|frame| {
                frame.clear();
                std::mem::swap(frame, pending);
            })
        });
        PENDING.with_borrow_mut(|pending| {
            FRAME.with_borrow_mut(|frame| {
                frame.clear();
                std::mem::swap(frame, pending);
            })
        });
    }

    /// The legacy worker can send its system click a frame earlier or later
    /// than the WinTab packet reaches egui. Only remove a matching tagged
    /// delivery from the drawing stream; widgets still receive it normally.
    pub fn legacy_mouse_echo(event: &egui::Event, scale: f32) -> bool {
        let (pos, button) = match event {
            egui::Event::PointerMoved(pos) => (*pos, None),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                ..
            } => (*pos, Some(*pressed)),
            _ => return false,
        };
        FRAME_MOUSE.with_borrow(|frame| {
            frame.iter().any(|&(at, edge)| {
                edge == button && (at.to_vec2() - pos.to_vec2() * scale).abs().max_elem() <= 2.0
            })
        })
    }

    pub fn eraser_end() -> bool {
        ERASER.load(Ordering::Relaxed)
    }

    pub fn observe_touch(id: u64) {
        let Ok(id) = u32::try_from(id) else { return };
        let mut info = POINTER_PEN_INFO::default();
        // First contact can activate a floating window before its first
        // focused paint pass has installed the native subclass.
        // SAFETY: the OS validates the pointer ID and writes into our struct.
        if unsafe { GetPointerPenInfo(id, &mut info) } != 0 {
            ERASER.store(
                info.penFlags & (PEN_FLAG_ERASER | PEN_FLAG_INVERTED) != 0,
                Ordering::Relaxed,
            );
            if !info.pointerInfo.hwndTarget.is_null() {
                watch(info.pointerInfo.hwndTarget);
            }
        }
    }

    fn watch(hwnd: HWND) {
        // A fixed subclass ID makes reinstalling on the same UI thread idempotent.
        // SAFETY: a live HWND on the UI thread; the callback forwards all messages.
        unsafe { SetWindowSubclass(hwnd, Some(subclass), 0x5355_4d49, 0) };
    }

    /// The main window's handle; 0 before [`install`].
    pub fn main_window() -> usize {
        MAIN.load(Ordering::Relaxed)
    }

    pub fn install(frame: &eframe::Frame) {
        if let Ok(handle) = frame.window_handle()
            && let RawWindowHandle::Win32(w) = handle.as_raw()
        {
            MAIN.store(w.hwnd.get() as usize, Ordering::Relaxed);
            watch(w.hwnd.get() as _);
        }
    }

    pub fn frame_packets(ctx: &egui::Context) -> Vec<PenPacket> {
        let root = MAIN.load(Ordering::Relaxed);
        let hwnd = if ctx.viewport_id() == egui::ViewportId::ROOT {
            root
        } else {
            if !ctx.input(|i| i.viewport().focused == Some(true)) {
                return Vec::new();
            }
            // Floating viewports own a separate native pointer stream.
            // SAFETY: read-only query, the returned handle is checked below.
            let hwnd = unsafe { GetForegroundWindow() };
            if hwnd.is_null()
                || hwnd as usize == root
                // SAFETY: the process-ID output is optional.
                || unsafe {
                    GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) != GetCurrentThreadId()
                }
            {
                return Vec::new();
            }
            watch(hwnd);
            hwnd as usize
        };
        FRAME.with_borrow(|frame| {
            frame
                .iter()
                .filter(|(w, _)| *w == hwnd)
                .map(|(_, packet)| *packet)
                .collect()
        })
    }

    fn sample(hwnd: HWND, info: &POINTER_PEN_INFO, leave: bool) {
        let flags = info.pointerInfo.pointerFlags;
        let phase = if leave || flags & POINTER_FLAG_CANCELED != 0 {
            PenPhase::Leave
        } else if flags & POINTER_FLAG_UP != 0 {
            PenPhase::Up
        } else if flags & POINTER_FLAG_DOWN != 0 {
            PenPhase::Down
        } else if flags & POINTER_FLAG_INCONTACT != 0 {
            PenPhase::Move
        } else {
            PenPhase::Hover
        };
        let mut origin = POINT::default();
        // SAFETY: the callback's live HWND and our writable POINT.
        if unsafe { ScreenToClient(hwnd, &mut origin) } == 0 {
            return;
        }
        // As in SAI 2, map the high-resolution HIMETRIC position from the
        // device rectangle to the display rectangle before applying client offsets.
        let mut device = RECT::default();
        let mut display = RECT::default();
        // SAFETY: the device handle comes from this packet; both RECTs are writable.
        let pos = if unsafe {
            GetPointerDeviceRects(info.pointerInfo.sourceDevice, &mut device, &mut display)
        } != 0
            && device.right != device.left
            && device.bottom != device.top
        {
            let axis = |p, a, b, c, d, offset| {
                let t = (f64::from(p) - f64::from(a)) / (f64::from(b) - f64::from(a));
                (t * (f64::from(d) - f64::from(c)) + f64::from(c) + f64::from(offset)) as f32
            };
            let p = info.pointerInfo.ptHimetricLocation;
            egui::pos2(
                axis(
                    p.x,
                    device.left,
                    device.right,
                    display.left,
                    display.right,
                    origin.x,
                ),
                axis(
                    p.y,
                    device.top,
                    device.bottom,
                    display.top,
                    display.bottom,
                    origin.y,
                ),
            )
        } else {
            let p = info.pointerInfo.ptPixelLocation;
            egui::pos2(p.x as f32 + origin.x as f32, p.y as f32 + origin.y as f32)
        };
        let pressure = if matches!(phase, PenPhase::Down | PenPhase::Move) {
            if info.penMask & PEN_MASK_PRESSURE != 0 {
                (info.pressure as f32 / 1024.0).clamp(0.0, 1.0)
            } else {
                1.0
            }
        } else {
            0.0
        };
        let eraser = info.penFlags & (PEN_FLAG_ERASER | PEN_FLAG_INVERTED) != 0;
        ERASER.store(eraser, Ordering::Relaxed);
        let packet = PenPacket {
            pos,
            pressure,
            phase,
            eraser,
            tip_angle: azimuth(
                (info.penMask & PEN_MASK_TILT_X != 0).then_some(info.tiltX),
                (info.penMask & PEN_MASK_TILT_Y != 0).then_some(info.tiltY),
            ),
        };
        LAST.with_borrow_mut(|last| {
            let key = (hwnd as usize, info.pointerInfo.pointerId);
            if phase == PenPhase::Leave {
                last.remove(&key);
            } else {
                last.insert(key, packet);
            }
        });
        PENDING.with_borrow_mut(|packets| packets.push((hwnd as usize, packet)));
    }

    unsafe extern "system" fn subclass(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if hwnd as usize == MAIN.load(Ordering::Relaxed)
            && matches!(msg, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK)
            // SAFETY: reads the current UI thread's message metadata.
            && unsafe { GetMessageExtraInfo() } as usize == crate::tablet::LEGACY_MOUSE_TAG
        {
            let pos = egui::pos2(lparam as i16 as f32, (lparam >> 16) as i16 as f32);
            let button = (msg != WM_MOUSEMOVE).then_some(msg != WM_LBUTTONUP);
            PENDING_MOUSE.with_borrow_mut(|pending| pending.push((pos, button)));
        }
        if matches!(msg, WM_CANCELMODE | WM_POINTERCAPTURECHANGED | WM_NCDESTROY) {
            let pointer = (wparam & 0xffff) as u32;
            LAST.with_borrow_mut(|last| {
                last.retain(|&(window, id), packet| {
                    if window != hwnd as usize
                        || (msg == WM_POINTERCAPTURECHANGED
                            && (id != pointer
                                || !matches!(packet.phase, PenPhase::Down | PenPhase::Move)))
                    {
                        return true;
                    }
                    // An ordinary capture change after UP still permits a
                    // hover tail. Losing capture during contact cancels it.
                    packet.phase = PenPhase::Leave;
                    packet.pressure = 0.0;
                    PENDING.with_borrow_mut(|pending| pending.push((window, *packet)));
                    false
                });
            });
        }
        if matches!(
            msg,
            WM_POINTERDOWN | WM_POINTERUP | WM_POINTERUPDATE | WM_POINTERLEAVE | WM_POINTERENTER
        ) {
            let id = (wparam & 0xffff) as u32;
            let mut info = POINTER_PEN_INFO::default();
            // Only pen IDs succeed. The history is newest first.
            // SAFETY: the pointer ID comes from this message; info is writable.
            if unsafe { GetPointerPenInfo(id, &mut info) } != 0 {
                let mut count = info.pointerInfo.historyCount.clamp(1, 100);
                if msg == WM_POINTERUPDATE && count > 1 {
                    let mut history = vec![POINTER_PEN_INFO::default(); count as usize];
                    // SAFETY: the buffer has room for the requested count of structs.
                    if unsafe { GetPointerPenInfoHistory(id, &mut count, history.as_mut_ptr()) }
                        != 0
                    {
                        for info in history.iter().take(count as usize).rev() {
                            sample(hwnd, info, false);
                        }
                    } else {
                        sample(hwnd, &info, false);
                    }
                } else {
                    sample(hwnd, &info, msg == WM_POINTERLEAVE);
                }
            } else if msg == WM_POINTERLEAVE
                && let Some(mut packet) =
                    LAST.with_borrow_mut(|last| last.remove(&(hwnd as usize, id)))
            {
                // An out-of-range pointer's info may already have expired.
                packet.phase = PenPhase::Leave;
                packet.pressure = 0.0;
                PENDING.with_borrow_mut(|pending| pending.push((hwnd as usize, packet)));
            }
        }
        // SAFETY: delegate the original HWND, message and arguments unchanged.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }
}

#[cfg(windows)]
pub use native::{
    begin_frame, eraser_end, frame_packets, install, legacy_mouse_echo, main_window, observe_touch,
};
#[cfg(not(windows))]
pub fn begin_frame() {}
#[cfg(not(windows))]
pub fn observe_touch(_id: u64) {}
#[cfg(not(windows))]
pub fn legacy_mouse_echo(_event: &egui::Event, _scale: f32) -> bool {
    false
}
#[cfg(not(windows))]
pub fn install(_frame: &eframe::Frame) {}
#[cfg(not(windows))]
pub fn eraser_end() -> bool {
    false
}
#[cfg(not(windows))]
pub fn frame_packets(_ctx: &egui::Context) -> Vec<PenPacket> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_tilt_azimuth_follows_sai_packet_axes() {
        assert_eq!(azimuth(None, None), None);
        assert_eq!(azimuth(Some(0), Some(0)), Some(0.0));
        assert_eq!(azimuth(Some(45), None), Some(0.0));
        assert_eq!(azimuth(None, Some(-90)), Some(-90.0));
        assert_eq!(azimuth(Some(45), Some(45)), Some(45.0));
    }
}
