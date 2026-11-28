//! Windows Shell namespace traversal and recycle-only file transfers.
//! These small COM ABI declarations use the SDK's ShObjIdl_core.h vtable order.

use crate::i18n::{tr, trf};
use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{NonNull, null_mut};
use windows_sys::Win32::UI::Shell::{
    BHID_Transfer, FOLDERID_RecycleBinFolder, SHGetKnownFolderItem, SIGDN_FILESYSPATH,
    SIGDN_NORMALDISPLAY,
};
use windows_sys::core::GUID;

const IID_SHELL_ITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);
const IID_TRANSFER_SOURCE: GUID = GUID::from_u128(0x00adb003_bde9_45c6_8e29_d09f9353e108);

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoTaskMemFree(ptr: *mut c_void);
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHCreateItemFromParsingName(
        path: *const u16,
        context: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> i32;
}

type Raw = *mut c_void;
type Out = *mut Raw;

#[repr(C)]
struct UnknownVtable {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(Raw) -> u32,
}

#[repr(C)]
struct ShellItemVtable {
    unknown: UnknownVtable,
    bind_to_handler: unsafe extern "system" fn(Raw, Raw, *const GUID, *const GUID, Out) -> i32,
    get_parent: unsafe extern "system" fn(Raw, Out) -> i32,
    get_display_name: unsafe extern "system" fn(Raw, i32, *mut *mut u16) -> i32,
}

#[repr(C)]
struct TransferVtable {
    unknown: UnknownVtable,
    // ITransferSource::{Advise, Unadvise, SetProperties, OpenItem, MoveItem}.
    preceding_methods: [usize; 5],
    recycle_item: unsafe extern "system" fn(Raw, Raw, Raw, u32, Out) -> i32,
}

struct Interface<T>(NonNull<*const T>);

impl<T> Interface<T> {
    /// Adopt exactly one reference of the interface type requested from COM.
    unsafe fn from_output(status: i32, ptr: Raw) -> io::Result<Self> {
        hresult(status)?;
        NonNull::new(ptr.cast())
            .map(Self)
            .ok_or_else(|| io::Error::other(tr("外壳未返回项目")))
    }

    fn raw(&self) -> Raw {
        self.0.as_ptr().cast()
    }

    fn vtable(&self) -> &T {
        // SAFETY: from_output adopts a live COM interface with vtable T; this
        // owning reference keeps both the interface and its vtable alive.
        unsafe { &**self.0.as_ptr() }
    }
}

impl<T> Drop for Interface<T> {
    fn drop(&mut self) {
        // SAFETY: every COM vtable begins with IUnknown. Release the one owned ref.
        unsafe {
            let table = *self.0.as_ptr().cast::<*const UnknownVtable>();
            ((*table).release)(self.raw());
        }
    }
}

fn hresult(status: i32) -> io::Result<()> {
    if status >= 0 {
        Ok(())
    } else {
        Err(io::Error::other(trf(
            "Windows 外壳操作失败（0x{status}）",
            &[("status", &format_args!("{status:08X}"))],
        )))
    }
}

struct Apartment(bool);

impl Apartment {
    fn enter() -> io::Result<Self> {
        // SAFETY: null reserved parameter; initialize this thread as an STA.
        let status = unsafe { CoInitializeEx(null_mut(), 2) };
        if status as u32 == 0x80010106 {
            return Ok(Self(false)); // RPC_E_CHANGED_MODE: COM already initialized.
        }
        hresult(status)?;
        Ok(Self(true))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances S_OK or S_FALSE on the same thread.
            unsafe { CoUninitialize() }
        }
    }
}

pub(super) fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut units: Vec<_> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    units.push(0);
    Ok(units)
}

pub(super) fn local_date(seconds: i64) -> Option<String> {
    // Microsoft's CRT struct tm contains these nine int members, in this order.
    #[derive(Default)]
    #[repr(C)]
    struct LocalTime {
        second: i32,
        minute: i32,
        hour: i32,
        day: i32,
        month: i32,
        year: i32,
        week_day: i32,
        year_day: i32,
        daylight: i32,
    }
    unsafe extern "C" {
        fn _localtime64_s(out: *mut LocalTime, seconds: *const i64) -> i32;
    }
    // Avoid invalid-parameter callbacks outside the supported 1970–3000 range.
    if !(0..=32_535_215_999).contains(&seconds) {
        return None;
    }
    let mut value = LocalTime::default();
    // SAFETY: both parameters are live and match the CRT layout for tm and __time64_t.
    if unsafe { _localtime64_s(&mut value, &seconds) } != 0 {
        return None;
    }
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        value.year + 1900,
        value.month + 1,
        value.day,
        value.hour,
        value.minute,
        value.second
    ))
}

type Item = Interface<ShellItemVtable>;

impl Item {
    fn from_path(path: &Path) -> io::Result<Self> {
        let path = wide(path)?;
        let mut ptr = null_mut();
        // SAFETY: terminated name and writable out pointer; IID matches Item.
        unsafe {
            let status =
                SHCreateItemFromParsingName(path.as_ptr(), null_mut(), &IID_SHELL_ITEM, &mut ptr);
            Self::from_output(status, ptr)
        }
    }

    fn parent(&self) -> io::Result<Self> {
        let mut ptr = null_mut();
        // SAFETY: GetParent returns an owning IShellItem reference on success.
        unsafe {
            let status = (self.vtable().get_parent)(self.raw(), &mut ptr);
            Self::from_output(status, ptr)
        }
    }

    fn name(&self, kind: i32) -> io::Result<String> {
        let mut ptr = null_mut();
        // SAFETY: GetDisplayName returns a COM-allocated terminated UTF-16 string.
        unsafe {
            hresult((self.vtable().get_display_name)(self.raw(), kind, &mut ptr))?;
            let ptr = NonNull::new(ptr).ok_or_else(|| io::Error::other(tr("外壳未返回名称")))?;
            let mut len = 0;
            while *ptr.as_ptr().add(len) != 0 {
                len += 1;
            }
            let result = String::from_utf16_lossy(std::slice::from_raw_parts(ptr.as_ptr(), len));
            CoTaskMemFree(ptr.as_ptr().cast());
            Ok(result)
        }
    }
}

pub(super) fn display_path(path: &Path) -> io::Result<String> {
    let _apartment = Apartment::enter()?;
    let mut item = Item::from_path(path)?;
    let mut parts = Vec::new();
    loop {
        parts.push(item.name(SIGDN_NORMALDISPLAY)?);
        // The SAI preferences example starts with the shell's drive label.
        if item
            .name(SIGDN_FILESYSPATH)
            .is_ok_and(|p| Path::new(&p).parent().is_none())
        {
            break;
        }
        match item.parent() {
            Ok(parent) => item = parent,
            Err(_) => break, // The shell Desktop has no parent.
        }
    }
    parts.reverse();
    Ok(parts.join(" / "))
}

pub(super) fn recycle(path: &Path) -> io::Result<()> {
    let _apartment = Apartment::enter()?;
    let item = Item::from_path(path)?;
    let parent = item.parent()?;
    let mut ptr = null_mut();
    // SAFETY: these calls each return an owned COM reference, with interface type
    // fixed by its IID or the method's IShellItem** signature. All inputs remain
    // alive until RecycleItem completes. No RemoveItem or DeleteFile fallback.
    unsafe {
        let status = (parent.vtable().bind_to_handler)(
            parent.raw(),
            null_mut(),
            &BHID_Transfer,
            &IID_TRANSFER_SOURCE,
            &mut ptr,
        );
        let transfer = Interface::<TransferVtable>::from_output(status, ptr)?;
        ptr = null_mut();
        let status = SHGetKnownFolderItem(
            &FOLDERID_RecycleBinFolder,
            0,
            null_mut(),
            &IID_SHELL_ITEM,
            &mut ptr,
        );
        let bin = Item::from_output(status, ptr)?;
        ptr = null_mut();
        let status =
            (transfer.vtable().recycle_item)(transfer.raw(), item.raw(), bin.raw(), 0, &mut ptr);
        // The SDK contract returns the recycled IShellItem in the destination.
        // A provider that skipped the transfer must not report success to the UI.
        let _recycled = Item::from_output(status, ptr)?;
    }
    Ok(())
}
