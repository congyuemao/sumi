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
static INBOX: Mutex<Inbox> = Mutex::new(Inbox {
    requests: Vec::new(),
    closed: false,
});

struct Inbox {
    requests: Vec<Vec<PathBuf>>,
    /// The window is closing and will not look here again. One lock for both
    /// fields: a request is either taken or refused, never taken and lost.
    closed: bool,
}

fn inbox() -> std::sync::MutexGuard<'static, Inbox> {
    INBOX.lock().unwrap_or_else(|e| e.into_inner())
}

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
    let mut inbox = inbox();
    if inbox.requests.is_empty() {
        return None;
    }
    Some(inbox.requests.drain(..).flatten().collect())
}

/// Queue a handed-over request for the window (the pipe thread, and the
/// self-test). False when the window is closing: the other start then has
/// to open its files itself.
pub fn deliver(files: Vec<PathBuf>) -> bool {
    let mut inbox = inbox();
    if !inbox.closed {
        inbox.requests.push(files);
    }
    !inbox.closed
}

/// The window is about to close: refuse what comes from now on. Closing can
/// take a while (saving, waiting for the undo history on disk), and a file
/// double-clicked meanwhile used to be accepted and never opened.
pub fn stop_accepting() {
    inbox().closed = true;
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
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError,
        HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
        PIPE_NOWAIT, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        PeekNamedPipe, SetNamedPipeHandleState, WaitNamedPipeW,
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

    /// How long either end waits for the other once they are connected. Both
    /// sides answer at once unless something is wrong, and the listener
    /// serves one client at a time: whoever keeps it waiting also keeps
    /// every other start waiting. Well under [`WAIT`], so a start behind one
    /// stuck client still gets its turn.
    const REPLY: Duration = Duration::from_secs(3);

    /// A connected pipe whose reads and writes give up at `deadline`.
    ///
    /// The pipe is switched to non-blocking calls instead of using a second
    /// thread or overlapped I/O: a blocked `ReadFile` on a pipe cannot be
    /// given a time limit, and a thread stuck in one cannot be ended.
    struct Patient {
        file: File,
        deadline: Instant,
    }

    impl Patient {
        fn new(file: File, deadline: Instant) -> std::io::Result<Self> {
            let mode = PIPE_READMODE_BYTE | PIPE_NOWAIT;
            // SAFETY: a live pipe handle; reads one u32, the rest is unused.
            let ok = unsafe {
                SetNamedPipeHandleState(
                    file.as_raw_handle() as HANDLE,
                    &mode,
                    std::ptr::null(),
                    std::ptr::null(),
                )
            };
            if ok == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Self { file, deadline })
        }

        fn pause(&self) -> std::io::Result<()> {
            if Instant::now() >= self.deadline {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(5));
            Ok(())
        }
    }

    impl Read for Patient {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            // Look first: on a non-blocking pipe `File::read` returns zero
            // bytes both for "nothing yet" and for "the other end is gone".
            loop {
                let mut ready = 0u32;
                // SAFETY: a live pipe handle; writes one u32, reads no data.
                let ok = unsafe {
                    PeekNamedPipe(
                        self.file.as_raw_handle() as HANDLE,
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null_mut(),
                        &mut ready,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if ready != 0 {
                    return self.file.read(buf);
                }
                self.pause()?;
            }
        }
    }

    impl Write for Patient {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            // A non-blocking write is all or nothing: more than the pipe's
            // buffer (4096 bytes) would never go through.
            let part = &buf[..buf.len().min(1024)];
            loop {
                match self.file.write(part) {
                    // Nothing fits until the other end has read.
                    Ok(0) if !part.is_empty() => self.pause()?,
                    result => return result,
                }
            }
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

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
                        let taken = deliver(files);
                        ctx.request_repaint();
                        taken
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

    /// The single-instance mutex: `Ok(Some)` when this process made it,
    /// `Ok(None)` when another sumi has it, `Err` when it cannot be made.
    fn take_mutex(name: &str) -> Result<Option<usize>, ()> {
        let name = to_wide(name);
        // SAFETY: a NUL-terminated name; no security attributes.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(());
        }
        // SAFETY: read right after CreateMutexW on this thread.
        if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            return Ok(Some(handle as usize));
        }
        // SAFETY: our own handle to the existing mutex, no longer needed.
        unsafe { CloseHandle(handle) };
        Ok(None)
    }

    pub(super) fn claim(files: &[PathBuf]) -> Claim {
        let (mutex, pipe) = names();
        claim_as(&mutex, &pipe, files, WAIT)
    }

    pub(super) fn claim_as(mutex: &str, pipe: &str, files: &[PathBuf], wait: Duration) -> Claim {
        let first = |mutex| {
            Claim::First(Instance {
                _mutex: mutex,
                pipe: pipe.to_owned(),
            })
        };
        match take_mutex(mutex) {
            Err(()) => return Claim::Alone,
            Ok(Some(handle)) => return first(handle),
            Ok(None) => {}
        }
        // While nobody listens, look whether the first sumi has ended in the
        // meantime (this start fell into its closing): then this one is the
        // first, at once and with the mutex, instead of waiting in vain.
        let mut taken = None;
        let handed = hand_over_while(pipe, files, wait, || {
            taken = take_mutex(mutex).ok().flatten();
            taken.is_none()
        });
        match taken {
            Some(handle) => first(handle),
            None if handed => Claim::Handed,
            None => Claim::Alone,
        }
    }

    /// Send `files` to the sumi listening on `pipe`; true once it answered.
    #[cfg(test)]
    pub(super) fn hand_over(pipe: &str, files: &[PathBuf], wait: Duration) -> bool {
        hand_over_while(pipe, files, wait, || true)
    }

    /// Send `files` to the sumi listening on `pipe`, waiting up to `wait` for
    /// it to listen, as long as `expected` says that it may still come. True
    /// once it answered that it took them.
    fn hand_over_while(
        pipe: &str,
        files: &[PathBuf],
        wait: Duration,
        mut expected: impl FnMut() -> bool,
    ) -> bool {
        let deadline = Instant::now() + wait;
        let wide_name = to_wide(pipe);
        loop {
            // Whoever made a pipe of this name may learn who we are, but not
            // act as us: a program that took the name first would otherwise
            // get the rights of an elevated sumi.
            let opened = OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(pipe);
            match opened {
                Ok(f) => {
                    let mut pid = 0u32;
                    // SAFETY: a live pipe handle; writes one u32.
                    if unsafe { GetNamedPipeServerProcessId(f.as_raw_handle() as HANDLE, &mut pid) }
                        != 0
                    {
                        // Let the running sumi take the foreground this start owns.
                        // SAFETY: a plain call with a process ID.
                        unsafe { AllowSetForegroundWindow(pid) };
                    }
                    // A suspended or stuck first sumi can have the pipe open
                    // and never read it.
                    let Ok(mut f) = Patient::new(f, deadline.max(Instant::now() + REPLY)) else {
                        return false;
                    };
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
                    if !expected() {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => return false,
            }
        }
    }

    /// Answer requests on `pipe` one after another, for as long as the
    /// process runs. `on_request` says whether the window takes the files;
    /// only then does the other start get its answer.
    pub(super) fn serve(pipe: &str, mut on_request: impl FnMut(Vec<PathBuf>) -> bool) {
        let name = to_wide(pipe);
        let mut retry = Duration::from_millis(50);
        loop {
            // FIRST_PIPE_INSTANCE every time: the previous instance is
            // closed, so this fails when someone else took the name. It
            // also fails while a client that was turned away still holds
            // its end, so try again instead of giving up for good.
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
                std::thread::sleep(retry);
                retry = (retry * 2).min(Duration::from_secs(30));
                continue;
            }
            retry = Duration::from_millis(50);
            // SAFETY: the pipe handle we just created; blocks until a client.
            let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            // SAFETY: we own the handle; the File closes it.
            let file = unsafe { File::from_raw_handle(handle as _) };
            if connected && let Ok(mut client) = Patient::new(file, Instant::now() + REPLY) {
                if let Some(files) = read_request(&mut client)
                    && on_request(files)
                    && client.write_all(&[1]).is_ok()
                {
                    // Disconnecting throws away what the client has not read
                    // yet: wait until it has the answer and closes its end.
                    client.deadline = Instant::now() + REPLY;
                    let _ = client.read(&mut [0u8; 1]);
                }
                // SAFETY: the live pipe handle, closed when `client` drops.
                unsafe { DisconnectNamedPipe(handle) };
            }
        }
    }

    #[cfg(test)]
    pub(super) mod tests {
        use super::*;

        /// What the end of the first process does to its mutex.
        pub(in super::super) fn end(first: Instance) {
            // SAFETY: the handle `take_mutex` returned; nobody uses it again.
            unsafe { CloseHandle(first._mutex as HANDLE) };
        }

        /// A pipe that lets clients connect and never reads or answers.
        pub(in super::super) fn unanswered_pipe(pipe: &str) -> [File; 2] {
            let name = to_wide(pipe);
            [(); 2].map(|()| {
                // SAFETY: a NUL-terminated name; the File owns the handle.
                unsafe {
                    let handle = CreateNamedPipeW(
                        name.as_ptr(),
                        PIPE_ACCESS_DUPLEX,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                        2,
                        4096,
                        4096,
                        0,
                        std::ptr::null(),
                    );
                    assert_ne!(handle, INVALID_HANDLE_VALUE);
                    File::from_raw_handle(handle as _)
                }
            })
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
        std::thread::spawn(move || imp::serve(&server, |files| tx.send(files).is_ok()));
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

    /// A listener on a pipe of its own; the requests it took arrive on the
    /// returned channel.
    #[cfg(windows)]
    fn listener(name: &str) -> (String, std::sync::mpsc::Receiver<Vec<PathBuf>>) {
        let pipe = format!(r"\\.\pipe\sumi-test-{name}-{}", std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        let server = pipe.clone();
        std::thread::spawn(move || imp::serve(&server, |files| tx.send(files).is_ok()));
        (pipe, rx)
    }

    /// Open the pipe as some other program would, once it is there.
    #[cfg(windows)]
    fn connect(pipe: &str) -> std::fs::File {
        for _ in 0..200 {
            if let Ok(f) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(pipe)
            {
                return f;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the listener did not start");
    }

    /// FA-09: a program that connected and said nothing held the pipe for
    /// good, and every later start waited ten seconds and opened a second
    /// window.
    #[cfg(windows)]
    #[test]
    fn a_silent_client_does_not_block_later_starts() {
        use std::time::Duration;
        let (pipe, rx) = listener("silent");
        let silent = connect(&pipe);
        let files = vec![PathBuf::from(r"C:\one.sai2")];
        assert!(imp::hand_over(&pipe, &files, Duration::from_secs(8)));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), files);
        drop(silent);
    }

    /// The same with half a request, and with a client that sent rubbish and
    /// keeps its end open after it was turned away.
    #[cfg(windows)]
    #[test]
    fn partial_and_malformed_clients_do_not_stop_the_listener() {
        use std::io::Write;
        use std::time::Duration;
        let (pipe, rx) = listener("rubbish");
        let files = vec![PathBuf::from(r"C:\one.sai2")];
        let whole = encode(&files);
        let mut kept = Vec::new();
        for bytes in [&b"GET / HTTP/1.1\r\n\r\n"[..], &whole[..whole.len() - 3]] {
            let mut client = connect(&pipe);
            client.write_all(bytes).unwrap();
            kept.push(client);
            assert!(imp::hand_over(&pipe, &files, Duration::from_secs(8)));
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), files);
        }
    }

    /// FA-10: the first sumi has the pipe but does not answer (suspended, or
    /// stuck in a driver). The new start must give up in time and open the
    /// files itself instead of staying in memory without a window.
    #[cfg(windows)]
    #[test]
    fn a_listener_that_never_answers_is_given_up() {
        use std::time::Duration;
        // The first instance of a pipe accepts one client; nobody reads it.
        let pipe = format!(r"\\.\pipe\sumi-test-hung-{}", std::process::id());
        let hung = imp::tests::unanswered_pipe(&pipe);
        // more than the pipe's buffer, so the write waits as well
        for files in [vec![], vec![PathBuf::from("x".repeat(20_000))]] {
            let (tx, rx) = std::sync::mpsc::channel();
            let name = pipe.clone();
            std::thread::spawn(move || {
                let _ = tx.send(imp::hand_over(&name, &files, Duration::from_millis(500)));
            });
            assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(false));
        }
        drop(hung);
    }

    /// Explorer starts one sumi per file for a large selection.
    #[cfg(windows)]
    #[test]
    fn many_starts_at_once_all_arrive() {
        use std::time::Duration;
        let (pipe, rx) = listener("many");
        let starts: Vec<_> = (0..24)
            .map(|i| {
                let pipe = pipe.clone();
                std::thread::spawn(move || {
                    let file = PathBuf::from(format!(r"C:\画\{i}.sai2"));
                    imp::hand_over(&pipe, &[file], Duration::from_secs(30))
                })
            })
            .collect();
        assert!(starts.into_iter().all(|t| t.join().unwrap()));
        let mut got: Vec<_> = (0..24)
            .flat_map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        got.sort();
        got.dedup();
        assert_eq!(got.len(), 24);
    }

    /// Paths near the system's limit of 32767 units, longer than the pipe's
    /// buffer, outside ASCII and outside the basic plane.
    #[cfg(windows)]
    #[test]
    fn very_long_and_non_ascii_paths_arrive_whole() {
        use std::time::Duration;
        let (pipe, rx) = listener("long");
        let folder = format!("\\{}", "画🎨é".repeat(60));
        let long = PathBuf::from(format!(r"\\?\C:{}\a.sai2", folder.repeat(130)));
        let files = vec![long, PathBuf::from("D:\\ü.png")];
        assert!(imp::hand_over(&pipe, &files, Duration::from_secs(5)));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), files);
    }

    /// FA-11: a start that falls into the first sumi's closing. The window
    /// takes nothing more, so the files must stay with the new start.
    #[cfg(windows)]
    #[test]
    fn a_closing_window_does_not_take_files_it_will_not_open() {
        use std::time::Duration;
        let pipe = format!(r"\\.\pipe\sumi-test-closing-{}", std::process::id());
        let server = pipe.clone();
        std::thread::spawn(move || imp::serve(&server, |_| false));
        assert!(!imp::hand_over(
            &pipe,
            &[PathBuf::from(r"C:\one.sai2")],
            Duration::from_secs(5)
        ));
    }

    /// FA-12: nobody listens any more and the first sumi ends while the new
    /// start waits: it takes over at once.
    #[cfg(windows)]
    #[test]
    fn a_start_during_the_first_ones_exit_becomes_the_first() {
        use std::time::{Duration, Instant};
        let id = std::process::id();
        let mutex = format!("Local\\sumi-test-exit-{id}");
        let pipe = format!(r"\\.\pipe\sumi-test-exit-{id}");
        let wait = Duration::from_secs(30);
        let Claim::First(first) = imp::claim_as(&mutex, &pipe, &[], wait) else {
            panic!("the first start");
        };
        let started = Instant::now();
        let second = std::thread::spawn(move || {
            matches!(imp::claim_as(&mutex, &pipe, &[], wait), Claim::First(_))
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(!second.is_finished(), "the first one still has the mutex");
        imp::tests::end(first);
        assert!(second.join().unwrap());
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
