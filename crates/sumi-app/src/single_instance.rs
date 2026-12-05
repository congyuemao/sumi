//! One sumi per sign-in session. Starting sumi again (a double-click on a
//! file in Explorer while sumi runs) hands that start's files to the running
//! sumi and quits; the running one comes to the front and opens them. A
//! start with no files only brings the running sumi to the front.
//!
//! The first start holds a named mutex and listens on a named pipe. Test
//! and measurement runs (the self-test, fixed window sizes, start-up timing)
//! always run on their own.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Mutex;

/// Files handed over by other starts, waiting for the next frame.
static INBOX: Mutex<Vec<Vec<PathBuf>>> = Mutex::new(Vec::new());

/// What this start does.
pub enum Claim {
    /// The first sumi: call [`Instance::listen`] once the window exists.
    First(Instance),
    /// The running sumi took this start's files; quit.
    Handed,
    /// Run on its own (a test run, or the running sumi did not answer).
    Alone,
}

/// Decide at start-up whether this is the first sumi.
pub fn claim(files: &[PathBuf]) -> Claim {
    let independent = ["SUMI_SELFTEST", "SUMI_WINDOW", "SUMI_STARTUP_TIMING"]
        .iter()
        .any(|v| std::env::var_os(v).is_some());
    if independent {
        return Claim::Alone;
    }
    imp::claim(files)
}

/// Requests handed over since the last call (several starts may arrive
/// together, one per file Explorer opened), in arrival order. `None` when
/// there were none; an empty list asks only to come to the front.
pub fn take() -> Option<Vec<PathBuf>> {
    let mut inbox = INBOX.lock().unwrap_or_else(|e| e.into_inner());
    if inbox.is_empty() {
        return None;
    }
    Some(inbox.drain(..).flatten().collect())
}

/// Queue a handed-over request for the window (the pipe thread, and the
/// self-test).
pub fn deliver(files: Vec<PathBuf>) {
    INBOX.lock().unwrap_or_else(|e| e.into_inner()).push(files);
}

const MAGIC: &[u8; 5] = b"SUMI\x01";
/// The longest request read (in UTF-16 units): far beyond any real list.
const MAX_UNITS: usize = 1 << 20;

/// A request on the pipe: the magic, the number of UTF-16 units, then the
/// paths as UTF-16 each ended by a 0 (paths need not be valid Unicode).
fn encode(files: &[PathBuf]) -> Vec<u8> {
    let units: Vec<u16> = files.iter().flat_map(|f| wide(f.as_os_str())).collect();
    let mut out = Vec::with_capacity(MAGIC.len() + 4 + units.len() * 2);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

fn read_request(r: &mut impl std::io::Read) -> Option<Vec<PathBuf>> {
    let mut head = [0u8; 9];
    r.read_exact(&mut head).ok()?;
    if &head[..5] != MAGIC {
        return None;
    }
    let count = u32::from_le_bytes(head[5..].try_into().ok()?) as usize;
    if count > MAX_UNITS {
        return None;
    }
    let mut bytes = vec![0u8; count * 2];
    r.read_exact(&mut bytes).ok()?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| u16::from_le_bytes(b))
        .collect();
    Some(
        units
            .split(|&u| u == 0)
            .filter(|p| !p.is_empty())
            .map(|p| PathBuf::from(from_wide(p)))
            .collect(),
    )
}

#[cfg(windows)]
fn wide(s: &std::ffi::OsStr) -> impl Iterator<Item = u16> + '_ {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0))
}

#[cfg(windows)]
fn from_wide(units: &[u16]) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    OsString::from_wide(units)
}

#[cfg(not(windows))]
fn wide(s: &std::ffi::OsStr) -> impl Iterator<Item = u16> + '_ {
    s.to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>()
        .into_iter()
}

#[cfg(not(windows))]
fn from_wide(units: &[u16]) -> OsString {
    String::from_utf16_lossy(units).into()
}

pub use imp::{Instance, bring_to_front};

#[cfg(windows)]
mod imp {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError,
        HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
    };
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };

    /// Bring the window to the front, restoring it when minimized. The
    /// start that handed the files over allowed this process to take the
    /// foreground. (egui's focus command would send a fake Alt key press
    /// to the system to force it.)
    pub fn bring_to_front(frame: &eframe::Frame) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = frame.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(window) = handle.as_raw() else {
            return;
        };
        let hwnd = window.hwnd.get() as windows_sys::Win32::Foundation::HWND;
        // SAFETY: this process's live top-level window, on the GUI thread.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }

    /// How long a second start waits for the first one's window: several
    /// starts arrive together when Explorer opens several files, and the
    /// first may still be creating its window.
    const WAIT: Duration = Duration::from_secs(10);

    /// The first sumi's claim. The mutex is never closed: it lasts as long
    /// as the process.
    pub struct Instance {
        _mutex: usize,
        pipe: String,
    }

    impl Instance {
        /// Answer later starts on a background thread; each request wakes
        /// the window.
        pub fn listen(self, ctx: eframe::egui::Context) {
            let _ = std::thread::Builder::new()
                .name("single instance".into())
                .spawn(move || {
                    let _claim = &self;
                    serve(&self.pipe, |files| {
                        deliver(files);
                        ctx.request_repaint();
                    });
                });
        }
    }

    fn names() -> (String, String) {
        let mut session = 0u32;
        // SAFETY: writes one u32 for this process's own ID.
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) };
        (
            "Local\\sumi-single-instance".to_owned(),
            format!(r"\\.\pipe\sumi-single-instance-{session}"),
        )
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn claim(files: &[PathBuf]) -> Claim {
        let (mutex, pipe) = names();
        let name = to_wide(&mutex);
        // SAFETY: a NUL-terminated name; no security attributes.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Claim::Alone;
        }
        // SAFETY: read right after CreateMutexW on this thread.
        if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            return Claim::First(Instance {
                _mutex: handle as usize,
                pipe,
            });
        }
        // SAFETY: our own handle to the existing mutex, no longer needed.
        unsafe { CloseHandle(handle) };
        if hand_over(&pipe, files, WAIT) {
            Claim::Handed
        } else {
            Claim::Alone
        }
    }

    /// Send `files` to the sumi listening on `pipe`; true once it answered.
    pub(super) fn hand_over(pipe: &str, files: &[PathBuf], wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        let wide_name = to_wide(pipe);
        loop {
            match OpenOptions::new().read(true).write(true).open(pipe) {
                Ok(mut f) => {
                    let mut pid = 0u32;
                    // SAFETY: a live pipe handle; writes one u32.
                    if unsafe { GetNamedPipeServerProcessId(f.as_raw_handle() as HANDLE, &mut pid) }
                        != 0
                    {
                        // Let the running sumi take the foreground this start owns.
                        // SAFETY: a plain call with a process ID.
                        unsafe { AllowSetForegroundWindow(pid) };
                    }
                    let mut ack = [0u8];
                    return f.write_all(&encode(files)).is_ok()
                        && f.read_exact(&mut ack).is_ok()
                        && ack[0] == 1;
                }
                Err(_) if Instant::now() >= deadline => return false,
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    // SAFETY: a NUL-terminated pipe name.
                    unsafe { WaitNamedPipeW(wide_name.as_ptr(), 500) };
                }
                // not listening yet: the first sumi is still starting
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => return false,
            }
        }
    }

    /// Answer requests on `pipe` one after another until the pipe cannot be
    /// created (another process owns the name).
    pub(super) fn serve(pipe: &str, mut on_request: impl FnMut(Vec<PathBuf>)) {
        let name = to_wide(pipe);
        loop {
            // FIRST_PIPE_INSTANCE every time: the previous instance is
            // closed, so this fails only when someone else took the name.
            // SAFETY: a NUL-terminated name; no security attributes.
            let handle = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    4096,
                    4096,
                    0,
                    std::ptr::null(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return;
            }
            // SAFETY: the pipe handle we just created; blocks until a client.
            let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            // SAFETY: we own the handle; the File closes it.
            let mut file = unsafe { File::from_raw_handle(handle as _) };
            if connected
                && let Some(files) = read_request(&mut file)
                && file.write_all(&[1]).is_ok()
            {
                on_request(files);
                // Disconnecting throws away what the client has not read
                // yet: wait until it has the answer and closes its end.
                let _ = file.read(&mut [0u8; 1]);
            }
            // SAFETY: the live pipe handle, closed when `file` drops.
            unsafe { DisconnectNamedPipe(handle) };
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub struct Instance;

    impl Instance {
        pub fn listen(self, _ctx: eframe::egui::Context) {}
    }

    pub fn bring_to_front(_frame: &eframe::Frame) {}

    pub(super) fn claim(_files: &[PathBuf]) -> Claim {
        Claim::Alone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip() {
        let files = vec![PathBuf::from(r"C:\画\a b.sai2"), PathBuf::from(r"D:\x.png")];
        let bytes = encode(&files);
        assert_eq!(read_request(&mut bytes.as_slice()), Some(files));
        assert_eq!(read_request(&mut encode(&[]).as_slice()), Some(vec![]));
    }

    #[test]
    fn bad_requests_are_dropped() {
        let mut wrong = encode(&[PathBuf::from("a")]);
        wrong[0] = b'X';
        assert_eq!(read_request(&mut wrong.as_slice()), None);
        let mut huge = MAGIC.to_vec();
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read_request(&mut huge.as_slice()), None);
        let short = &encode(&[PathBuf::from("abc")])[..10];
        assert_eq!(read_request(&mut &short[..]), None);
    }

    #[cfg(windows)]
    #[test]
    fn unpaired_surrogates_survive() {
        let odd = from_wide(&[0x61, 0xD800, 0x62]);
        let files = vec![PathBuf::from(odd)];
        assert_eq!(read_request(&mut encode(&files).as_slice()), Some(files));
    }

    #[cfg(windows)]
    #[test]
    fn a_second_start_hands_its_files_over() {
        use std::time::Duration;
        let pipe = format!(r"\\.\pipe\sumi-single-instance-test-{}", std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        let server = pipe.clone();
        std::thread::spawn(move || {
            imp::serve(&server, |files| {
                let _ = tx.send(files);
            })
        });
        let first = vec![PathBuf::from(r"C:\one.sai2")];
        assert!(imp::hand_over(&pipe, &first, Duration::from_secs(5)));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), first);
        // the listener keeps answering, also a start without files
        assert!(imp::hand_over(&pipe, &[], Duration::from_secs(5)));
        assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().is_empty());
        // nobody listening: give up after the wait
        let none = format!("{pipe}-none");
        assert!(!imp::hand_over(&none, &first, Duration::from_millis(200)));
    }
}
