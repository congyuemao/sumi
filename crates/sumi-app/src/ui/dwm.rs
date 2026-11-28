//! Window-system details of sumi's undecorated window on Windows.
//!
//! egui asks winit for a drop shadow on undecorated windows; winit gets it
//! by keeping a 1-px non-client strip at the top, which shifts the client
//! area and makes Windows stretch the picture vertically by a pixel (all
//! horizontal lines blur). sumi switches the shadow off, as SAI has none
//! of that strip, and colours the 1-px border Windows 11 draws around
//! windows like SAI's frame.

use eframe::egui::Color32;

#[cfg(windows)]
pub fn set_border_color(frame: &eframe::Frame, c: Color32) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DwmSetWindowAttribute,
    };

    let Ok(handle) = frame.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(w) = handle.as_raw() {
        // COLORREF is 0x00BBGGRR
        let color: u32 = c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16;
        for attr in [DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR] {
            // SAFETY: a live window handle from eframe and a 4-byte COLORREF,
            // as both attributes expect; older Windows versions just return
            // an error, which is ignored.
            unsafe {
                DwmSetWindowAttribute(
                    w.hwnd.get() as _,
                    attr as u32,
                    (&color as *const u32).cast(),
                    4,
                );
            }
        }
    }
}

#[cfg(not(windows))]
pub fn set_border_color(_frame: &eframe::Frame, _c: Color32) {}

/// Turn off winit's drop-shadow strip (see the module notes).
#[cfg(windows)]
pub fn no_shadow_strip(frame: &eframe::Frame) {
    use winit::platform::windows::WindowExtWindows as _;
    if let Some(w) = frame.winit_window() {
        w.set_undecorated_shadow(false);
    }
}

#[cfg(not(windows))]
pub fn no_shadow_strip(_frame: &eframe::Frame) {}

/// Whether a 1-px strip sits above the client area (not any more, see
/// [`no_shadow_strip`]).
pub const TOP_STRIP: bool = false;
