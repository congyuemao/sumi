//! WinTab 1.1 ABI, loaded only when selected. No vendor SDK/link dependency.
//! https://developer-docs.wacom.com/docs/icbt/windows/wintab/wintab-reference/

use eframe::egui;
use std::ffi::{CStr, c_void};

use super::{Coordinates, TabletError};
use crate::i18n::tr;
use crate::ui::config::TabletApi;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE, HWND};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
#[path = "legacy.rs"]
mod legacy;

use super::{Packet, PacketSource, PressureRange};

type Context = *mut c_void;
type Info = unsafe extern "system" fn(u32, u32, *mut c_void) -> u32;
type Open = unsafe extern "system" fn(HWND, *mut LogContext, i32) -> Context;
type Close = unsafe extern "system" fn(Context) -> i32;
type PacketsGet = unsafe extern "system" fn(Context, i32, *mut c_void) -> i32;
type Get = unsafe extern "system" fn(Context, *mut LogContext) -> i32;
type GetPacket = unsafe extern "system" fn(Context, u32, *mut c_void) -> i32;
type Enable = unsafe extern "system" fn(Context, i32) -> i32;
type QueueSizeSet = unsafe extern "system" fn(Context, i32) -> i32;

const WTI_DEFSYSCTX: u32 = 4;
const WTI_DEVICES: u32 = 100;
const WTI_DSCTXS: u32 = 400;
const DVC_NPRESSURE: u32 = 15;
const DVC_ORIENTATION: u32 = 17;
const PK_ORIENTATION: u32 = 0x1000;
const CXO_SYSTEM: u32 = 1;
const CXO_MESSAGES: u32 = 4;
const PACKET_DATA: u32 = 0x0002 | 0x0020 | 0x0040 | 0x0080 | 0x0100 | 0x0400;

#[repr(C)]
struct LogContext {
    name: [u16; 40],
    options: u32,
    status: u32,
    locks: u32,
    msg_base: u32,
    device: u32,
    pkt_rate: u32,
    pkt_data: u32,
    pkt_mode: u32,
    move_mask: u32,
    btn_down_mask: u32,
    btn_up_mask: u32,
    in_org: [i32; 3],
    in_ext: [i32; 3],
    out_org: [i32; 3],
    out_ext: [i32; 3],
    sensitivity: [u32; 3],
    sys_mode: i32,
    sys_org: [i32; 2],
    sys_ext: [i32; 2],
    sys_sensitivity: [u32; 2],
}

impl Default for LogContext {
    fn default() -> Self {
        // SAFETY: LOGCONTEXT contains only integers and integer arrays.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Axis {
    min: i32,
    max: i32,
    units: u32,
    resolution: u32,
}

impl Axis {
    // SAI 2 uses channel 5 for pen azimuth. Barrel twist is a separate axis.
    fn azimuth(self, value: i32) -> Option<f32> {
        (self.max > self.min).then(|| {
            let t = (f64::from(value) - f64::from(self.min))
                / (f64::from(self.max) - f64::from(self.min));
            let angle = (360.0 * t.clamp(0.0, 1.0) - 90.0) as f32;
            if angle > 180.0 { angle - 360.0 } else { angle }
        })
    }
}

#[derive(Clone, Copy)]
struct Mapping {
    output_origin: [i32; 2],
    output_extent: [i32; 2],
    system_origin: [i32; 2],
    system_extent: [i32; 2],
}

impl Mapping {
    fn new(context: &LogContext) -> Result<Self, TabletError> {
        if context.out_ext[..2].contains(&0) || context.sys_ext.contains(&0) {
            return Err(TabletError::Message(|| tr("WTGetW 返回空坐标范围")));
        }
        Ok(Self {
            output_origin: [context.out_org[0], context.out_org[1]],
            output_extent: [context.out_ext[0], context.out_ext[1]],
            system_origin: context.sys_org,
            system_extent: context.sys_ext,
        })
    }

    fn screen(self, x: i32, y: i32) -> [f64; 2] {
        let normalized = [
            (f64::from(x) - f64::from(self.output_origin[0])) / f64::from(self.output_extent[0]),
            1.0 - (f64::from(y) - f64::from(self.output_origin[1]))
                / f64::from(self.output_extent[1]),
        ];
        std::array::from_fn(|i| {
            normalized[i] * f64::from(self.system_extent[i]) + f64::from(self.system_origin[i])
        })
    }
}

struct Library(HMODULE);

impl Library {
    fn load(name: &[u16]) -> Result<Self, TabletError> {
        // Tablet drivers install wintab32.dll into System32. Searching only
        // there keeps a planted copy beside sumi.exe or in the current folder
        // from being loaded.
        // SAFETY: callers supply a terminated UTF-16 DLL name.
        let module = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            Err(TabletError::Library(
                std::io::Error::last_os_error().to_string(),
            ))
        } else {
            Ok(Self(module))
        }
    }

    fn symbol(&self, name: &CStr) -> Result<unsafe extern "system" fn() -> isize, TabletError> {
        // SAFETY: the library is live and the symbol name is terminated.
        unsafe { GetProcAddress(self.0, name.as_ptr().cast()) }
            .ok_or_else(|| TabletError::MissingSymbol(name.to_string_lossy().into_owned()))
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: this owns exactly one successful LoadLibraryExW reference.
        unsafe { FreeLibrary(self.0) };
    }
}

struct Api {
    // Function pointers never outlive this library, including during WTClose.
    _library: Option<Library>,
    info: Info,
    open: Open,
    close: Close,
    packets_get: PacketsGet,
    get: Get,
    packet: GetPacket,
    enable: Enable,
    overlap: Enable,
    queue_size_set: QueueSizeSet,
}

impl Api {
    fn load() -> Result<Self, TabletError> {
        let name: Vec<u16> = "wintab32.dll\0".encode_utf16().collect();
        let library = Library::load(&name)?;
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                let proc = library.symbol($name)?;
                // SAFETY: each export is assigned its documented WinTab ABI.
                unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(proc) }
            }};
        }
        Ok(Self {
            info: symbol!(c"WTInfoW", Info),
            open: symbol!(c"WTOpenW", Open),
            close: symbol!(c"WTClose", Close),
            packets_get: symbol!(c"WTPacketsGet", PacketsGet),
            get: symbol!(c"WTGetW", Get),
            packet: symbol!(c"WTPacket", GetPacket),
            enable: symbol!(c"WTEnable", Enable),
            overlap: symbol!(c"WTOverlap", Enable),
            queue_size_set: symbol!(c"WTQueueSizeSet", QueueSizeSet),
            _library: Some(library),
        })
    }

    fn context(&self, category: u32) -> Result<LogContext, TabletError> {
        let mut context = LogContext::default();
        // SAFETY: query the byte count before supplying the correctly sized
        // LOGCONTEXTW buffer. Only this known structure is requested here.
        unsafe {
            if (self.info)(category, 0, std::ptr::null_mut()) as usize != size_of::<LogContext>()
                || (self.info)(category, 0, (&mut context as *mut LogContext).cast()) == 0
            {
                return Err(TabletError::Message(|| tr("WTInfoW 无法读取数位板上下文")));
            }
        }
        Ok(context)
    }

    fn pressure_range(&self, device: u32) -> Result<PressureRange, TabletError> {
        let mut axis = Axis::default();
        let category = WTI_DEVICES
            .checked_add(device)
            .ok_or(TabletError::Message(|| tr("WinTab 设备编号无效")))?;
        // SAFETY: DVC_NPRESSURE returns AXIS; verify its size before writing.
        unsafe {
            if (self.info)(category, DVC_NPRESSURE, std::ptr::null_mut()) as usize
                != size_of::<Axis>()
                || (self.info)(category, DVC_NPRESSURE, (&mut axis as *mut Axis).cast()) == 0
            {
                return Err(TabletError::Message(|| tr("WTInfoW 无法读取笔压范围")));
            }
        }
        PressureRange::new(axis.min, axis.max)
    }

    fn effective_context(
        &self,
        handle: Context,
        orientation: Option<Axis>,
    ) -> Result<(LogContext, Mapping), TabletError> {
        let mut context = LogContext::default();
        // SAFETY: WTOpenW returned handle; WTGetW writes one LOGCONTEXTW.
        if unsafe { (self.get)(handle, &mut context) } == 0
            || context.pkt_data & !PK_ORIENTATION != PACKET_DATA
            || (context.pkt_data & PK_ORIENTATION != 0 && orientation.is_none())
            || context.pkt_mode != 0
        {
            return Err(TabletError::Message(|| tr("WTGetW 无法确认数据包布局")));
        }
        let mapping = Mapping::new(&context)?;
        Ok((context, mapping))
    }

    fn orientation(&self, device: u32) -> Option<Axis> {
        let category = WTI_DEVICES.checked_add(device)?;
        let mut axes = [Axis::default(); 3];
        let bytes = size_of_val(&axes) as u32;
        // SAFETY: the driver must report exactly three AXIS records.
        unsafe {
            if (self.info)(category, DVC_ORIENTATION, std::ptr::null_mut()) == bytes
                && (self.info)(category, DVC_ORIENTATION, axes.as_mut_ptr().cast()) == bytes
                && axes[0].max > axes[0].min
            {
                return Some(axes[0]);
            }
        }
        None
    }

    fn button_map(&self, cursor: u32) -> [u8; 32] {
        let mut map = [0u8; 32];
        if let Some(category) = 200u32.checked_add(cursor) {
            // SAFETY: CSR_SYSBTNMAP is a byte per logical button. Check the
            // requested byte count against map's capacity before the read.
            unsafe {
                let count = (self.info)(category, 8, std::ptr::null_mut());
                if (1..=32).contains(&count) {
                    (self.info)(category, 8, map.as_mut_ptr().cast());
                }
            }
        }
        map
    }

    fn cursor_inverted(&self, cursor: u32) -> bool {
        let Some(category) = 200u32.checked_add(cursor) else {
            return false;
        };
        let mut capabilities = 0u32;
        // SAFETY: CSR_CAPABILITIES (19) returns one UINT; older drivers may
        // omit it, in which case the packet's TPS_INVERT still applies.
        unsafe {
            (self.info)(category, 19, std::ptr::null_mut()) == 4
                && (self.info)(category, 19, (&mut capabilities as *mut u32).cast()) == 4
                && capabilities & 4 != 0
        }
    }
}

pub(super) struct Native {
    api: Api,
    context: Context,
    range: PressureRange,
    cursor: Option<(u32, bool, [u8; 32])>,
    orientation: Option<Axis>,
    mapping: Mapping,
    main: HWND,
    msg_base: u32,
    legacy: bool,
}

pub(super) fn open(
    frame: &eframe::Frame,
    api: TabletApi,
    coordinates: Coordinates,
) -> Result<Box<dyn PacketSource>, TabletError> {
    let handle = frame
        .window_handle()
        .map_err(|e| TabletError::WindowHandle(e.to_string()))?;
    let RawWindowHandle::Win32(window) = handle.as_raw() else {
        return Err(TabletError::Message(|| tr("主窗口不是 Win32 窗口")));
    };
    let hwnd = window.hwnd.get() as HWND;
    if api == TabletApi::WinTabVer1 {
        Ok(Box::new(legacy::Worker::open(hwnd, coordinates)?))
    } else {
        Ok(Box::new(Native::open_api(Api::load()?, hwnd, hwnd, false)?))
    }
}

impl Native {
    fn open_api(api: Api, hwnd: HWND, main: HWND, legacy: bool) -> Result<Self, TabletError> {
        let mut context = if legacy {
            api.context(WTI_DSCTXS).or_else(|_| api.context(3))?
        } else {
            api.context(WTI_DEFSYSCTX)?
        };
        if context.device == u32::MAX {
            // Virtual tablets have no single pressure range. Bind the first
            // device's system context so packets and AXIS describe one device.
            context = api.context(WTI_DSCTXS)?;
        }
        let range = api.pressure_range(context.device)?;
        let mut orientation = api.orientation(context.device);
        context.name = [0; 40];
        for (to, ch) in context.name.iter_mut().zip("sumi pressure".encode_utf16()) {
            *to = ch;
        }
        // The main window polls; the legacy worker receives WT_PACKET and
        // synthesizes the system pointer itself.
        context.options = if legacy { CXO_MESSAGES } else { CXO_SYSTEM };
        context.pkt_data = PACKET_DATA
            | if orientation.is_some() {
                PK_ORIENTATION
            } else {
                0
            };
        context.pkt_mode = 0;
        context.move_mask = context.pkt_data;
        context.btn_up_mask = context.btn_down_mask;
        // SAFETY: hwnd belongs to this backend. The context starts disabled.
        let mut handle = unsafe { (api.open)(hwnd, &mut context, 0) };
        if handle.is_null() && orientation.is_some() {
            // Some drivers advertise their axis globally, yet reject it for this context.
            context.pkt_data = PACKET_DATA;
            context.move_mask = PACKET_DATA;
            orientation = None;
            // SAFETY: same valid HWND and LOGCONTEXTW, with a reduced packet mask.
            handle = unsafe { (api.open)(hwnd, &mut context, 0) };
        }
        if handle.is_null() {
            // WTOpen does not promise to set GetLastError, so do not report a
            // stale OS error as if it explained the driver's failure.
            return Err(TabletError::Message(|| {
                tr("WTOpenW 失败：驱动无法打开数位板上下文")
            }));
        }
        let (context, mapping) = match api.effective_context(handle, orientation) {
            Ok(result) => result,
            Err(error) => {
                // SAFETY: this handle has passed WTOpenW and has not been transferred.
                unsafe { (api.close)(handle) };
                return Err(error);
            }
        };
        if context.pkt_data & PK_ORIENTATION == 0 {
            orientation = None;
        }
        // SAFETY: the context is live. Rejecting a resize keeps its existing queue.
        unsafe { (api.queue_size_set)(handle, 128) };
        Ok(Self {
            api,
            context: handle,
            range,
            cursor: None,
            orientation,
            mapping,
            main,
            legacy,
            msg_base: context.msg_base,
        })
    }

    fn decode(&mut self, words: &[u32]) -> (Packet, [f64; 2]) {
        let cursor = words[1];
        if self.cursor.is_none_or(|(id, _, _)| id != cursor) {
            let map = if self.legacy {
                self.api.button_map(cursor)
            } else {
                [0; 32]
            };
            self.cursor = Some((cursor, self.api.cursor_inverted(cursor), map));
        }
        let inverted = self.cursor.is_some_and(|(_, inverted, _)| inverted);
        let packet = Packet {
            status: words[0] | if inverted { super::TPS_INVERT } else { 0 },
            cursor,
            buttons: words[2],
            pressure: words[5],
            client_pos: None,
            tip_angle: self
                .orientation
                .and_then(|axis| axis.azimuth(words[6] as i32)),
        };
        (
            packet,
            self.mapping.screen(words[3] as i32, words[4] as i32),
        )
    }

    fn client_origin(&self) -> Result<POINT, TabletError> {
        let mut origin = POINT::default();
        // SAFETY: origin is an initialized, writable POINT for the live main HWND.
        if unsafe { ClientToScreen(self.main, &mut origin) } == 0 {
            Err(TabletError::Message(|| tr("无法取得主窗口坐标")))
        } else {
            Ok(origin)
        }
    }

    fn refresh_mapping(&mut self) -> Result<(), TabletError> {
        let (context, mapping) = self.api.effective_context(self.context, self.orientation)?;
        self.mapping = mapping;
        if context.pkt_data & PK_ORIENTATION == 0 {
            self.orientation = None;
        }
        self.cursor = None;
        Ok(())
    }
}

fn client_position(screen: [f64; 2], origin: POINT) -> egui::Pos2 {
    egui::pos2(
        (screen[0] - f64::from(origin.x)) as f32,
        (screen[1] - f64::from(origin.y)) as f32,
    )
}

impl PacketSource for Native {
    fn range(&self) -> PressureRange {
        self.range
    }

    fn packets(&mut self) -> Result<Vec<Packet>, TabletError> {
        let mut packets = Vec::new();
        let origin = self.client_origin()?;
        let stride = if self.orientation.is_some() { 9 } else { 6 };
        // Bound work if a broken driver never reports an empty queue.
        for _ in 0..32 {
            let mut batch = [0u32; 128 * 9];
            // SAFETY: the buffer holds 128 packets of exactly lcPktData's
            // layout, with all fields in absolute mode. Context is live.
            let count =
                unsafe { (self.api.packets_get)(self.context, 128, batch.as_mut_ptr().cast()) };
            if !(0..=128).contains(&count) {
                return Err(TabletError::Message(|| {
                    tr("WTPacketsGet 返回无效数据包数量")
                }));
            }
            for words in batch[..count as usize * stride].chunks_exact(stride) {
                let (mut packet, screen) = self.decode(words);
                packet.client_pos = Some(client_position(screen, origin));
                packets.push(packet);
            }
            if count < 128 {
                return Ok(packets);
            }
        }
        Err(TabletError::Message(|| tr("WTPacketsGet 队列持续溢出")))
    }

    fn enable(&mut self, enabled: bool) -> Result<(), TabletError> {
        // SAFETY: both calls operate on the owned live context, on the UI
        // thread. Overlap is raised only when the main window gains focus.
        unsafe {
            if (self.api.enable)(self.context, i32::from(enabled)) == 0 {
                return Err(TabletError::Message(|| tr("WTEnable 失败")));
            }
            if enabled && (self.api.overlap)(self.context, 1) == 0 {
                return Err(TabletError::Message(|| tr("WTOverlap 失败")));
            }
        }
        if enabled {
            self.refresh_mapping()?;
        }
        Ok(())
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: close the context once, before Api unloads the DLL.
        unsafe {
            (self.api.enable)(self.context, 0);
            (self.api.close)(self.context);
        }
    }
}

/// Exercise the real loader's missing-file path and the real context-opening
/// code with an ABI-compatible driver whose WTOpenW returns NULL.
pub(super) fn selftest_errors() -> [Result<(), TabletError>; 2] {
    let name: Vec<u16> = "sumi-selftest-no-such-wintab-73f4.dll\0"
        .encode_utf16()
        .collect();
    let missing = Library::load(&name).map(drop);
    unsafe extern "system" fn info(category: u32, index: u32, out: *mut c_void) -> u32 {
        if category == WTI_DEFSYSCTX && index == 0 {
            if !out.is_null() {
                // SAFETY: open_api supplies a checked LOGCONTEXTW buffer.
                unsafe { out.cast::<LogContext>().write(LogContext::default()) };
            }
            size_of::<LogContext>() as u32
        } else if category == WTI_DEVICES && index == DVC_NPRESSURE {
            if !out.is_null() {
                // SAFETY: pressure_range supplies a checked AXIS buffer.
                unsafe {
                    out.cast::<Axis>().write(Axis {
                        max: 1023,
                        ..Default::default()
                    })
                };
            }
            size_of::<Axis>() as u32
        } else {
            0
        }
    }
    unsafe extern "system" fn open(_: HWND, _: *mut LogContext, _: i32) -> Context {
        std::ptr::null_mut()
    }
    unsafe extern "system" fn close(_: Context) -> i32 {
        1
    }
    unsafe extern "system" fn enable(_: Context, _: i32) -> i32 {
        1
    }
    unsafe extern "system" fn packets(_: Context, _: i32, _: *mut c_void) -> i32 {
        0
    }
    unsafe extern "system" fn get(_: Context, _: *mut LogContext) -> i32 {
        0
    }
    unsafe extern "system" fn packet(_: Context, _: u32, _: *mut c_void) -> i32 {
        0
    }
    let api = Api {
        _library: None,
        info,
        open,
        close,
        packets_get: packets,
        get,
        packet,
        enable,
        overlap: enable,
        queue_size_set: enable,
    };
    [
        missing,
        Native::open_api(api, std::ptr::null_mut(), std::ptr::null_mut(), false).map(drop),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_layout() {
        assert_eq!(size_of::<LogContext>(), 212);
        assert_eq!(std::mem::offset_of!(LogContext, pkt_data), 104);
        assert_eq!(std::mem::offset_of!(LogContext, sys_mode), 184);
        assert_eq!(size_of::<Axis>(), 16);
        let [missing, open] = selftest_errors();
        assert!(
            missing
                .unwrap_err()
                .to_string()
                .contains("无法加载 wintab32.dll")
        );
        assert!(open.unwrap_err().to_string().contains("WTOpenW 失败"));
    }

    #[test]
    fn absolute_mapping_respects_both_origins_extents_and_y_direction() {
        let mut context = LogContext {
            out_org: [100, 200, 0],
            out_ext: [4000, 2000, 0],
            sys_org: [-1920, -120],
            sys_ext: [1920, 1080],
            ..Default::default()
        };
        let mapping = Mapping::new(&context).unwrap();
        assert_eq!(mapping.screen(100, 2200), [-1920.0, -120.0]);
        assert_eq!(mapping.screen(2100, 1200), [-960.0, 420.0]);
        assert_eq!(mapping.screen(4100, 200), [0.0, 960.0]);
        context.out_ext[1] = -2000;
        assert_eq!(
            Mapping::new(&context).unwrap().screen(2100, -800),
            [-960.0, 420.0]
        );
        context.out_ext[1] = 0;
        assert!(Mapping::new(&context).is_err());
    }

    #[test]
    fn orientation_uses_azimuth_range_and_quarter_turn() {
        let axis = Axis {
            min: 100,
            max: 4100,
            ..Default::default()
        };
        for (value, expected) in [
            (0, -90.0),
            (1100, 0.0),
            (2100, 90.0),
            (3100, 180.0),
            (4100, -90.0),
        ] {
            assert_eq!(axis.azimuth(value), Some(expected));
        }
        assert_eq!(Axis::default().azimuth(0), None);
    }
}
