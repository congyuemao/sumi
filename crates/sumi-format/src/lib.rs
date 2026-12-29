//! Reading and writing PaintTool SAI 2 canvases (`.sai2`).
//!
//! Ported from GrazySAI (`crates/paint-formats/src/sai2.rs`, `sai2_pixels.rs`,
//! `sai2_write.rs`, `sai2_doc.rs`, `jssf.rs`, commit
//! 0dece6ff075471c662c1aaf62d67ff750df37fc9), MIT License, Copyright (c) 2026
//! grazyping; see THIRD-PARTY-NOTICES.md.
//!
//! What is read: the layer tree — raster layers (name, opacity, visibility,
//! blend mode, clipping, locks, flags, paper texture, layer effects,
//! pixels) and folders (the same properties, plus pass-through) nested as in
//! the file — layer masks on layers and folders (values and flags as
//! stored), the canvas background, resolution and effect color. Linework,
//! shape and text layers are rendered from their editable content. Perspective
//! layers and unreadable or unknown blocks are kept and written back unchanged.
//! Everything approximated or kept without being understood is
//! reported in [`Loaded::warnings`].
//!
//! What is written: the same tree (folders as `fold` records, masks as
//! `lmsk` + `mpix`), plus the flattened image (`intg`) and, for canvases
//! from 512 px, the thumbnail (`thum`), in the same layout GrazySAI uses.
//! SAI 2 (2024-08-14) opens files sumi saves (reported by the user,
//! 2026-11-15; folders, masks and kept vector data not checked one by one).
//! sumi's mask on/off switch
//! is kept in a private nested `smsk` block. A file saved by sumi and read
//! back saves to the same bytes.
//!
//! Pixels: the file stores premultiplied BGRA as u16 with 0x4000 = 1.0;
//! sumi stores premultiplied RGBA u16 with 0x8000 = 1.0, so a file value
//! `v` becomes `2v` (exact) and sumi values are rounded to the file's grid
//! when saved.
//!
//! Besides `.sai2`: [`snapshot`] is sumi's own lossless document format and
//! [`history`] the recovery points and on-disk edit history built on it.

mod bitmap;
pub use bitmap::BitmapFormat;
mod container;
pub mod history;
mod ids;
mod jpeg;
pub use jpeg::{Subsampling, encode_pixels as encode_jpeg_pixels, export_jpeg};
mod jssf;
mod pixels;
pub mod psd;
mod psd_doc;
pub use psd_doc::{PSD_MAX_SIDE, load_psd, load_psd_bytes, psd_bytes, save_psd};
mod read;
mod sai1;
pub use sai1::{load_sai1, load_sai1_bytes, read_sai1_thumbnail};
pub mod snapshot;
pub mod ssd;
mod thumbnail;
pub use thumbnail::read_sai2_thumbnail;
mod write;

/// The harness is shared with the integration tests in `tests/`.
#[cfg(test)]
#[path = "../tests/fault/mod.rs"]
mod fault;
#[cfg(test)]
mod tests;
// `sumi_format::...` in the shared harness means this crate here.
#[cfg(test)]
extern crate self as sumi_format;
#[cfg(test)]
mod fault_tests;

use std::path::Path;

use sumi_core::Document;

/// Why a file could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    /// The bytes are not a well-formed `.sai2` file.
    #[error("not a valid .sai2 file: {0}")]
    Malformed(String),
    /// A malformed SAI Ver.1 virtual filesystem or document record.
    #[error("not a valid SAI Ver.1 file: {0}")]
    MalformedSai1(String),
    /// A well-formed file (or document) that sumi cannot handle, such as a
    /// canvas larger than sumi allows.
    #[error("{0}")]
    Unsupported(String),
    /// A limit or problem worded for people (see `sumi_core::notice`).
    #[error("{0}")]
    Notice(#[from] sumi_core::Notice),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn bad(msg: impl Into<String>) -> Error {
    Error::Malformed(msg.into())
}

/// An imported document and any notes about its conversion.
#[derive(Debug)]
pub struct Loaded {
    pub doc: Document,
    /// Short notes about anything that was approximated or skipped.
    pub warnings: Vec<sumi_core::Notice>,
}

/// Read a `.sai2` file.
pub fn load(path: &Path) -> Result<Loaded> {
    read::load(std::io::BufReader::new(std::fs::File::open(path)?))
}

/// Read a `.sai2` file that is already in memory.
pub fn load_bytes(bytes: &[u8]) -> Result<Loaded> {
    read::load(std::io::Cursor::new(bytes))
}

/// Write `doc` as a `.sai2` file. The file is written next to `path` first
/// and then moved into place, so a failed save leaves an old file intact.
pub fn save(doc: &Document, path: &Path) -> Result<()> {
    save_with(doc, path, true)
}

/// Like [`save`] for a name that did not exist when it was chosen: if a
/// file appears there meanwhile (another window saving the same new name),
/// it is left alone and this fails with an `AlreadyExists` I/O error.
pub fn save_new(doc: &Document, path: &Path) -> Result<()> {
    save_with(doc, path, false)
}

fn save_with(doc: &Document, path: &Path, replace: bool) -> Result<()> {
    use std::io::Write;
    write_atomic_publish(path, replace, |file| {
        let mut out = std::io::BufWriter::with_capacity(64 * 1024, file);
        write::save(doc, &mut out)?;
        Ok(out.flush()?)
    })
}

/// Publish only a complete export, even if two callers use the same path.
fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<()> {
    write_atomic_result(path, |file| Ok(write(file)?))
}

fn write_atomic_result(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<()>,
) -> Result<()> {
    write_atomic_publish(path, true, write)
}

/// Move a finished temporary file to `path` without replacing a file that
/// is there. Both hard-link creation and the Windows move claim the name atomically.
fn publish_new(tmp: &Path, path: &Path) -> std::io::Result<()> {
    use std::{fs, io::ErrorKind};
    match fs::hard_link(tmp, path) {
        Ok(()) => {
            cleanup_published_temp(tmp, || fs::remove_file(tmp), sumi_core::crashlog::log_dir);
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(e),
        #[cfg(windows)]
        Err(_) => move_new(tmp, path),
        #[cfg(not(windows))]
        Err(e) => Err(e),
    }
}

/// The destination is already complete. Report a lingering temporary name
/// even when the window has no console.
fn cleanup_published_temp(
    tmp: &Path,
    mut remove: impl FnMut() -> std::io::Result<()>,
    log_dir: impl FnOnce() -> std::path::PathBuf,
) {
    use std::{fs, io::Write};
    if let Err(err) = remove().or_else(|_| remove()) {
        let message = sumi_core::crashlog::scrub(&format!(
            "could not remove published temporary file {}: {err}",
            tmp.display()
        ));
        let dir = log_dir();
        let logged = fs::create_dir_all(&dir)
            .and_then(|()| {
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("save-warnings.log"))
            })
            .and_then(|mut file| writeln!(file, "{message}"));
        if logged.is_err() {
            let _ = writeln!(std::io::stderr().lock(), "{message}");
        }
    }
}

#[test]
fn published_temp_cleanup_retries_and_logs_persistent_failure() {
    use std::{fs, io};
    let root = std::env::temp_dir().join(format!("sumi-link-cleanup-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let tmp = root.join("draft.tmp");
    let dest = root.join("drawing.sai2");
    fs::write(&tmp, b"drawing").unwrap();
    fs::hard_link(&tmp, &dest).unwrap();
    let logs = root.join("logs");
    for persistent in [true, false] {
        let mut attempts = 0;
        cleanup_published_temp(
            &tmp,
            || {
                attempts += 1;
                if persistent || attempts == 1 {
                    Err(io::Error::other("simulated deletion failure"))
                } else {
                    fs::remove_file(&tmp)
                }
            },
            || logs.clone(),
        );
        assert_eq!(attempts, 2);
        assert_eq!(tmp.exists(), persistent);
        assert_eq!(fs::read(&dest).unwrap(), b"drawing");
    }
    let warnings = fs::read_to_string(logs.join("save-warnings.log")).unwrap();
    assert_eq!(warnings.lines().count(), 1);
    assert!(warnings.contains("draft.tmp") && warnings.contains("simulated deletion failure"));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
fn move_new(tmp: &Path, path: &Path) -> std::io::Result<()> {
    use std::io;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
    }

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        // Canonical paths have the `\\?\` prefix, without which this function
        // stops at 260 characters. The standard library adds it by itself for
        // its own calls. The file need not exist yet, so only its folder is
        // resolved.
        let folder = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let path = std::fs::canonicalize(folder)?.join(name);
        let mut units: Vec<u16> = path.as_os_str().encode_wide().collect();
        if units.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "NUL in file path",
            ));
        }
        units.push(0);
        Ok(units)
    }

    let source = wide(tmp)?;
    let destination = wide(path)?;
    // SAFETY: both terminated UTF-16 buffers live through the call. Zero flags
    // request a same-volume move that fails if the destination already exists
    // (ERROR_ALREADY_EXISTS, which std reports as `AlreadyExists`). Other
    // failures keep their own error so the message says what went wrong.
    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn concurrent_move_new_keeps_the_first_complete_file() {
    use std::{fs, io::ErrorKind, sync::Barrier, thread};
    let root = std::env::temp_dir().join(format!("sumi-move-new-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let target = root.join("drawing.sai2");
    let ready = Barrier::new(2);
    let publish = |value| {
        let tmp = root.join(format!("{value}.tmp"));
        fs::write(&tmp, [value]).unwrap();
        ready.wait();
        move_new(&tmp, &target)
            .map(|()| value)
            .map_err(|err| err.kind())
    };
    let (a, b) = thread::scope(|threads| {
        let first = threads.spawn(|| publish(1));
        (publish(2), first.join().unwrap())
    });
    let winner = match (a, b) {
        (Ok(value), Err(ErrorKind::AlreadyExists)) | (Err(ErrorKind::AlreadyExists), Ok(value)) => {
            value
        }
        results => panic!("unexpected move results: {results:?}"),
    };
    assert_eq!(fs::read(target).unwrap(), [winner]);
    fs::remove_dir_all(root).unwrap();
}

/// A temporary file that is deleted when it goes out of scope: after an
/// error, but also while a panic in an encoder unwinds. Once published the
/// name no longer exists and deleting it does nothing.
struct TempFile(std::path::PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn write_atomic_publish(
    path: &Path,
    replace: bool,
    write: impl FnOnce(&mut std::fs::File) -> Result<()>,
) -> Result<()> {
    // The rename can reach the disk before the data does. Without the sync a
    // power cut right after saving can leave an empty or zero-filled file
    // where the previous version of the drawing was.
    write_atomic_steps(path, write, sumi_core::io::sync_if_possible, |tmp, path| {
        if replace {
            sumi_core::io::replace_file(tmp, path)
        } else {
            publish_new(tmp, path)
        }
    })
}

/// [`write_atomic_publish`] with its last two steps passed in, so that tests
/// can let each of them fail.
fn write_atomic_steps(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<()>,
    sync: impl FnOnce(&std::fs::File) -> std::io::Result<()>,
    publish: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<()> {
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = &*sumi_core::io::save_target(path);
    // Same-directory rename as the other format writers. Each concurrent
    // export owns its temporary file, including on errors.
    let (tmp, mut file) = loop {
        let tmp = path.with_file_name(format!(
            ".sumi-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        if path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(tmp.file_name().unwrap()))
        {
            continue;
        }
        match fs::File::create_new(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    };
    // Declared before `file` is moved below, so on every path the handle is
    // closed first: Windows does not delete a file that is still open.
    let tmp = TempFile(tmp);
    let write_and_close = move || -> Result<()> {
        write(&mut file)?;
        Ok(sync(&file)?)
    };
    write_and_close()?;
    Ok(publish(&tmp.0, path)?)
}

/// Encode `doc` as the bytes of a `.sai2` file.
pub fn save_bytes(doc: &Document) -> Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    write::save(doc, &mut out)?;
    Ok(out.into_inner())
}

/// Whether saving `doc` gives the drawing in the file at `path`, which was
/// read as `loaded`.
///
/// Reopening a file can bring back its undo history by replaying the recorded
/// session. The replay runs with this version's rules, the file may come from
/// a version with others (a rotated pen line lands elsewhere, a default layer
/// name is in another language), and a text layer depends on the fonts
/// installed. What the user saved is what is in the file, so a replay counts
/// only when it gives exactly that.
///
/// The comparison is made on saved bytes because the file keeps less than a
/// document does: pixels are rounded and paint outside the canvas is dropped.
/// A file read and saved again gives the same bytes, so `loaded` can stand in
/// for a file whose bytes an older version packed differently.
pub fn saves_as(doc: &Document, path: &Path, loaded: &Document) -> bool {
    let Ok(bytes) = save_bytes(doc) else {
        return false;
    };
    std::fs::read(path).is_ok_and(|file| file == bytes)
        || save_bytes(loaded).is_ok_and(|again| again == bytes)
}

/// The flattened image stored in a `.sai2` file (the `intg` block), as
/// straight RGBA8, row-major, `width * height * 4` bytes, with the canvas
/// size. This dense preview is subject to the decoded image budget.
pub fn read_flattened(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let info = container::parse(bytes)?;
    read::check_size(&info)?;
    if u64::from(info.width) * u64::from(info.height) > sumi_core::io::MAX_IMAGE_PIXELS as u64 {
        return Err(
            sumi_core::Notice::OutOfMemory(sumi_core::notice::Memory::CompositePreview).into(),
        );
    }
    let e = info
        .entries
        .iter()
        .find(|e| &e.tag == b"intg")
        .ok_or_else(|| bad("the file has no flattened image"))?;
    // SAI derives the channel count from the header's background byte:
    // 3 for an opaque canvas, 4 (with alpha) for a transparent one
    let planes = if info.bg_code & 0x0F != 0 { 3 } else { 4 };
    let rgba = pixels::decode_intg(e.data(bytes), info.width, info.height, planes)?;
    Ok((info.width, info.height, rgba))
}

/// Number of worker threads for per-layer encoding and decoding.
pub(crate) fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Runs `work` at the same time on the calling thread and on up to
/// `workers - 1` more. `work` takes its next piece from something shared until
/// nothing is left, so it does not matter how many threads there turn out to
/// be: when the system cannot make another one, the rest do its share.
/// (`Scope::spawn` would panic then, in the middle of a save.)
///
/// A panic in `work` is raised again here, with its own message.
pub(crate) fn share_work(workers: usize, work: impl Fn() + Sync) {
    share_work_with(workers, std::thread::Builder::new, work);
}

/// `builder` makes each thread's settings; a test passes impossible ones.
fn share_work_with(
    workers: usize,
    builder: impl Fn() -> std::thread::Builder,
    work: impl Fn() + Sync,
) {
    std::thread::scope(|scope| {
        let helpers: Vec<_> = (1..workers)
            .map_while(|_| builder().spawn_scoped(scope, &work).ok())
            .collect();
        work();
        // Joined by hand: left to the scope, a helper's panic would arrive
        // as "a scoped thread panicked".
        for helper in helpers {
            if let Err(panic) = helper.join() {
                std::panic::resume_unwind(panic);
            }
        }
    });
}

/// `f(0), f(1), …, f(count - 1)` computed on [`threads`] threads, in order.
/// A panic in `f` is re-raised on the calling thread.
pub(crate) fn par_map<T: Send>(count: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = threads().min(count);
    if workers <= 1 {
        return (0..count).map(f).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::with_capacity(count));
    share_work(workers, || {
        let mut mine = Vec::new();
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if i >= count {
                break;
            }
            mine.push((i, f(i)));
        }
        done.lock().unwrap_or_else(|e| e.into_inner()).extend(mine);
    });
    let mut done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, v)| v).collect()
}

#[cfg(test)]
mod text_tests;

#[cfg(test)]
mod persgrid_tests;
