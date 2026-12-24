//! Recovery points and the history kept on disk.
//!
//! Every editing session writes a folder under the history root:
//!
//! - `base.snap`: the document when the session started (a lossless
//!   [`crate::snapshot`]), written in the background;
//! - `journal.jsonl`: one line per change, in order — a command (with the
//!   undo merge key it was applied with), an undo, a redo, or a save;
//! - `checkpoint.snap`: a later snapshot including its journal entry count
//!   (older sessions kept this count separately in `checkpoint.json`);
//! - `meta.json`: when it started and which file it belongs to;
//! - `lock`: held open while the session runs (a session whose lock can be
//!   taken was left by a program that ended);
//! - `closed`: written when the session ended normally;
//! - `protected`: optional marker exempting the session from automatic cleanup
//!   (sumi's own; SAI has no manual lock).
//!
//! Retention follows SAI 2's recovery window. History up to the last save is
//! linked to that file when the save was `.sai2` and the file is still what
//! was saved. A session is then 锁定 (all locked) when nothing changed after
//! that save and 部分锁定 (partly locked) when it did; otherwise it is
//! 删除目标 (deletion target). Crashed sessions are always locked. Cleanup
//! deletes deletion targets after the unlinked retention period, cuts the
//! unlinked tail of a partly locked session after that period, and (sumi's
//! own setting) deletes linked sessions after the linked period.
//!
//! Because commands are deterministic, replaying the journal on the base
//! snapshot gives the document back exactly, with its undo history — that
//! is how a session is recovered after a crash and how the history of a
//! `.sai2` file comes back when it is opened again (SAI 2's "keep recovery
//! points and history" options). Replaying from the checkpoint is faster
//! but brings back only the history after it.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sumi_core::{Command, Document, Editor};

use crate::{Error, Result, bad, snapshot};

/// One journal line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "snake_case")]
pub enum Entry {
    /// A command that was applied (with the undo merge key, if any).
    Apply {
        cmd: Command,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        merge: Option<u64>,
        #[serde(default)]
        author: sumi_core::command::Author,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        batch: Option<u64>,
    },
    Undo,
    Redo,
    ClearRedo,
    /// A rolled-back batch brought back the redo history from before it.
    RestoreRedo,
    BeginBatch,
    EndBatch,
    /// The document was saved to `path`; the file then had this size and
    /// modification time (milliseconds since 1970).
    Saved {
        path: String,
        size: u64,
        mtime: u64,
    },
    /// The file (or a folder holding it) was renamed from `from` to `to`
    /// in sumi's file viewer: earlier saves to a path under `from` now
    /// live under `to`.
    Moved {
        from: String,
        to: String,
    },
}

/// Return the unmatched components, using Windows' case-insensitive name comparison.
pub fn strip_base<'a>(path: &'a Path, base: &Path) -> Option<&'a Path> {
    #[cfg(not(windows))]
    {
        path.strip_prefix(base).ok()
    }
    #[cfg(windows)]
    {
        let mut rest = path.components();
        for want in base.components() {
            if !same_component(rest.next()?, want) {
                return None;
            }
        }
        Some(rest.as_path())
    }
}

#[cfg(windows)]
fn same_component(a: std::path::Component<'_>, b: std::path::Component<'_>) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};

    fn uppercase(unit: u16) -> u16 {
        let Some(c) = char::from_u32(u32::from(unit)) else {
            return unit;
        };
        let mut upper = c.to_uppercase();
        match (upper.next(), upper.next()) {
            (Some(c), None) => u16::try_from(u32::from(c)).unwrap_or(unit),
            _ => unit,
        }
    }
    let same_name = |a: &std::ffi::OsStr, b: &std::ffi::OsStr| {
        a.encode_wide()
            .map(uppercase)
            .eq(b.encode_wide().map(uppercase))
    };
    a == b
        || match (a, b) {
            (Component::Normal(a), Component::Normal(b)) => same_name(a, b),
            (Component::Prefix(a), Component::Prefix(b)) => match (a.kind(), b.kind()) {
                (Prefix::UNC(a, x), Prefix::UNC(b, y))
                | (Prefix::VerbatimUNC(a, x), Prefix::VerbatimUNC(b, y)) => {
                    same_name(a, b) && same_name(x, y)
                }
                (Prefix::DeviceNS(a), Prefix::DeviceNS(b))
                | (Prefix::Verbatim(a), Prefix::Verbatim(b)) => same_name(a, b),
                _ => false,
            },
            _ => false,
        }
}

/// `path` after renaming `from` to `to`, if it was `from` or under it.
fn moved_path(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = strip_base(path, from)?;
    Some(if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    })
}

/// Where the file saved at journal line `line` is now, following the
/// renames recorded after it.
fn path_after_moves(journal: &[Entry], line: usize, path: &str) -> PathBuf {
    let mut path = PathBuf::from(path);
    for e in &journal[line + 1..] {
        if let Entry::Moved { from, to } = e
            && let Some(moved) = moved_path(&path, Path::new(from), Path::new(to))
        {
            path = moved;
        }
    }
    path
}

impl From<sumi_core::command::RecordedEdit> for Entry {
    fn from(edit: sumi_core::command::RecordedEdit) -> Self {
        use sumi_core::command::RecordedEdit;
        match edit {
            RecordedEdit::Apply {
                cmd,
                merge,
                author,
                batch,
            } => Self::Apply {
                cmd: *cmd,
                merge,
                author,
                batch: Some(batch),
            },
            RecordedEdit::Undo => Self::Undo,
            RecordedEdit::Redo => Self::Redo,
            RecordedEdit::ClearRedo => Self::ClearRedo,
            RecordedEdit::RestoreRedo => Self::RestoreRedo,
            RecordedEdit::BeginBatch => Self::BeginBatch,
            RecordedEdit::EndBatch => Self::EndBatch,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Meta {
    created: u64,
    #[serde(default)]
    file: Option<String>,
    /// The last file saved. It is here and not in the journal line, because
    /// the journal's format is shared with other versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved: Option<SavedContent>,
}

/// Size and time do not prove that a file is still the one sumi saved: tools
/// that restore or synchronise files keep the time. Reopening a file replaces
/// it by its recorded history, so the content has to match too.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedContent {
    /// The journal line of the save, counted from 1.
    line: usize,
    crc: u32,
}

/// The length and CRC-32 of a file.
fn content(path: &Path) -> std::io::Result<(u64, u32)> {
    let mut crc = flate2::CrcReader::new(File::open(path)?);
    let len = std::io::copy(&mut crc, &mut std::io::sink())?;
    Ok((len, crc.crc().sum()))
}

#[derive(Deserialize)]
struct CheckpointInfo {
    entries: usize,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn mtime_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

/// Write `bytes` to `path` through a temporary file, so a crash never leaves
/// half a file under the real name.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic_with(path, |file| file.write_all(bytes))
}

/// Write a compressed snapshot through [`write_atomic_with`], blob by blob.
fn write_snapshot(path: &Path, encoded: &snapshot::Encoded) -> std::io::Result<()> {
    write_atomic_with(path, |file| {
        let mut out = BufWriter::new(file);
        encoded.write_to(&mut out)?;
        out.flush()
    })
}

fn write_atomic_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    // A leftover name may be a link planted in the folder; removing it only
    // drops the link, and create_new never writes through one.
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    write(&mut f)?;
    // On disk before the name moves, so a power loss leaves the old file
    // or the whole new one, never a renamed empty one.
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, path)
}

/// Files a session folder may hold (see the module docs; `.tmp` are
/// [`write_atomic`]'s half-written copies).
const SESSION_FILES: &[&str] = &[
    "lock",
    "meta.json",
    "journal.jsonl",
    "journal.tmp",
    "base.snap",
    "base.tmp",
    "meta.tmp",
    "checkpoint.json",
    "checkpoint.snap",
    "checkpoint.tmp",
    "closed",
    "protected",
    "spill.bin",
];

/// Whether `dir` is a session folder made by [`Session::start`]: named
/// `<created ms>-<pid>[-<n>]` (a moved session has no lock file, so the
/// name is the mark; deleting also needs [`only_session_files`]). The user can choose
/// the history root, so it may also hold folders of their own; those must
/// never be listed, locked or deleted.
fn is_session_dir(dir: &Path) -> bool {
    let named = dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        let parts: Vec<&str> = n.split('-').collect();
        (2..=3).contains(&parts.len())
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    });
    named && dir.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Whether everything inside `dir` is a file sumi writes into sessions, and
/// something in it shows that sumi did, so deleting the folder cannot take
/// anything else with it. The names alone do not show it: a folder of the
/// user's called `2026-12` that holds a `meta.json` has both.
fn only_session_files(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    rd.flatten().all(|e| {
        e.file_type().is_ok_and(|t| t.is_file())
            && e.file_name()
                .to_str()
                .is_some_and(|n| SESSION_FILES.contains(&n))
    }) && made_by_sumi(dir)
}

/// Either `meta.json` has the time in the folder's name, or the name is a
/// time in milliseconds (13 digits from 2001 to 2286, which no date written
/// as digits has) and there is a file only a session has. An unfinished
/// deletion or start can leave any of them out.
fn made_by_sumi(dir: &Path) -> bool {
    let Some(created) = dir
        .file_name()
        .and_then(|n| n.to_str()?.split('-').next()?.parse::<u64>().ok())
    else {
        return false;
    };
    let meta = fs::read(dir.join("meta.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Meta>(&b).ok());
    meta.is_some_and(|m| m.created == created)
        || (1_000_000_000_000..10_000_000_000_000).contains(&created)
            && ["lock", "journal.jsonl", "base.snap", "checkpoint.snap"]
                .iter()
                .any(|name| dir.join(name).is_file())
}

/// Take a session's lock, unless another program holds it. Looking at a lock
/// ([`in_use`]) or scanning the file for viruses also keeps it for a moment,
/// so one refusal does not count yet.
fn take_lock(path: &Path) -> std::io::Result<File> {
    let patience = Instant::now() + Duration::from_millis(60);
    loop {
        match try_lock(path) {
            Err(e) if held_elsewhere(&e) && Instant::now() < patience => {
                std::thread::sleep(Duration::from_millis(3));
            }
            result => return result,
        }
    }
}

/// Whether opening a lock file failed because somebody has it open, and not
/// for another reason (it is read-only, the disk is gone).
fn held_elsewhere(e: &std::io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    if cfg!(windows) {
        e.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
    } else {
        e.kind() == std::io::ErrorKind::WouldBlock
    }
}

/// Whether a running program holds the lock. Several programs can look at the
/// same time without taking each other for the owner: unlike the owner, they
/// share the file.
fn in_use(path: &Path) -> bool {
    let probe = || -> std::io::Result<()> {
        let file = File::open(path)?;
        #[cfg(unix)]
        flock(&file, 1 | 4)?; // LOCK_SH | LOCK_NB
        drop(file);
        Ok(())
    };
    // Only a scanner lets go within this time.
    for _ in 0..3 {
        match probe() {
            Err(e) if held_elsewhere(&e) => std::thread::sleep(Duration::from_millis(2)),
            _ => return false,
        }
    }
    true
}

#[cfg(unix)]
fn flock(file: &File, operation: std::ffi::c_int) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn flock(fd: std::ffi::c_int, operation: std::ffi::c_int) -> std::ffi::c_int;
    }
    // SAFETY: `file` keeps the descriptor open for the call, which has no
    // other requirement.
    if unsafe { flock(file.as_raw_fd(), operation) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Open the lock file so no other process can (Windows: no sharing).
fn try_lock(path: &Path) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    let file = o.open(path)?;
    #[cfg(unix)]
    flock(&file, 2 | 4)?; // LOCK_EX | LOCK_NB
    Ok(file)
}

/// Where sessions are kept: `SUMI_HISTORY_DIR`, else
/// `%LOCALAPPDATA%\sumi\history` (`~/.local/share/sumi/history` elsewhere).
pub fn default_root() -> PathBuf {
    if let Some(d) = std::env::var_os("SUMI_HISTORY_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("sumi").join("history")
}

/// The window and standalone server use the same retention settings.
/// Zero days keeps sessions indefinitely.
pub fn retention(days: u32) -> Duration {
    Duration::from_secs(if days == 0 {
        u64::MAX / 1000
    } else {
        u64::from(days) * 86400
    })
}

/// Standalone journals have their own recovery picker and the same retention
/// policy as window journals. Older window sessions stay directly under root.
pub fn mcp_root(root: &Path) -> PathBuf {
    root.join("mcp")
}

/// Window crashes stay in the recovery picker. Standalone crashes expire.
fn session_roots(root: &Path) -> [(PathBuf, bool); 2] {
    [(root.to_owned(), true), (mcp_root(root), false)]
}

/// Record this program's start in `root/run.dat` and return the previous
/// start (0 when there is none). SAI 2 writes its start time to `run.dat`
/// and offers recovery at start-up only for projects that crashed after the
/// previous start. Older crashed sessions stay in the recovery window
/// because cleanup skips them.
pub fn swap_run_marker(root: &Path) -> u64 {
    let path = root.join("run.dat");
    let previous = fs::read(&path)
        .ok()
        .and_then(|b| {
            b.get(..8)
                .map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()))
        })
        .unwrap_or(0);
    let _ = fs::create_dir_all(root).and_then(|()| write_atomic(&path, &now_ms().to_le_bytes()));
    previous
}

/// Standalone MCP journals have no recovery window to delete a crash from,
/// so there crashed sessions still expire like ended ones (sumi's choice).
pub fn prune_all(root: &Path, with_file: Duration, without_file: Duration) -> usize {
    session_roots(root)
        .into_iter()
        .map(|(dir, keep_crashed)| prune_with(&dir, with_file, without_file, keep_crashed))
        .sum()
}

/// Tells whether a journal changed between two moments
/// ([`Session::resume_unchanged`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    len: u64,
    crc: u32,
}

impl Stamp {
    pub fn of(dir: &Path) -> Result<Stamp> {
        let (len, crc) = content(&dir.join("journal.jsonl"))?;
        Ok(Stamp { len, crc })
    }
}

/// A session being recorded.
pub struct Session {
    dir: PathBuf,
    journal: BufWriter<File>,
    _lock: File,
    entries: usize,
    /// The length of the journal, with the lines in `held`.
    bytes: u64,
    since_checkpoint: usize,
    last_checkpoint: Instant,
    writing: Option<Writing>,
    /// Added to every merge key; not zero in a continued session. See
    /// [`Self::record`].
    key_offset: u64,
    /// The undo and redo steps that replaying can reach at this point.
    steps: Steps,
    /// The journal cannot be replayed from the base snapshot to its end any
    /// more, only from the latest checkpoint. `steps` counts from there.
    rebased: bool,
    /// Lines not yet in the journal, waiting for a checkpoint.
    held: Option<Held>,
    /// A base snapshot that could not be written, until it is reported.
    base_error: Option<std::io::Error>,
    checkpoint_failed: Option<Instant>,
    /// Why the journal stopped.
    failed: Option<String>,
}

/// Lines that cannot be replayed from the snapshots there are.
///
/// An editor can have undo steps from before its session: a reopened file
/// gets back the history from its old session, a picture is placed before
/// its canvas is recorded, a damaged session is recorded anew. Undoing such
/// a step is a line nothing can replay, and with it everything after. So that
/// line and the following ones wait here until a checkpoint that contains
/// their result is on disk. Whenever the program is killed, the journal ends
/// either before them or behind that checkpoint.
#[derive(Default)]
struct Held {
    lines: Vec<u8>,
    /// Where the first line starts that the checkpoint being written (if
    /// any) does not make replayable. `None`: it covers all of them.
    uncovered: Option<usize>,
}

/// A snapshot being written in the background.
struct Writing {
    handle: std::thread::JoinHandle<std::io::Result<()>>,
    /// The base snapshot: without it the session cannot be recovered.
    base: bool,
}

impl Writing {
    fn spawn(base: bool, write: impl FnOnce() -> std::io::Result<()> + Send + 'static) -> Self {
        Writing {
            handle: std::thread::spawn(write),
            base,
        }
    }

    fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }

    fn join(self) -> std::io::Result<()> {
        self.handle
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("the snapshot writer stopped")))
    }
}

/// How a session opens its own journal. On Windows others may read it but
/// not change or delete it: a file deleted while it is open takes every
/// further line without an error, and there would be nothing to recover.
fn journal_options() -> OpenOptions {
    #[allow(unused_mut)]
    let mut o = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        o.share_mode(FILE_SHARE_READ);
    }
    o
}

fn encode_error(e: Error) -> std::io::Error {
    match e {
        Error::Io(e) => e,
        e => std::io::Error::other(e.to_string()),
    }
}

impl Session {
    /// Start recording a session for `doc` (opened from `file`, if any)
    /// under `root`. The base snapshot is written in the background.
    pub fn start(root: &Path, doc: &Document, file: Option<&Path>) -> Result<Session> {
        fs::create_dir_all(root)?;
        let created = now_ms();
        let stem = format!("{created}-{}", std::process::id());
        let mut dir = root.join(&stem);
        let mut n = 0;
        loop {
            match fs::create_dir(&dir) {
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    n += 1;
                    dir = root.join(format!("{stem}-{n}"));
                }
                Err(e) => return Err(e.into()),
            }
        }
        let lock = take_lock(&dir.join("lock"))?;
        let meta = Meta {
            created,
            file: file.map(|p| p.to_string_lossy().into_owned()),
            saved: None,
        };
        write_atomic(
            &dir.join("meta.json"),
            &serde_json::to_vec(&meta).map_err(|e| bad(e.to_string()))?,
        )?;
        let journal = BufWriter::new(
            journal_options()
                .create(true)
                .append(true)
                .open(dir.join("journal.jsonl"))?,
        );
        // a clone shares the pixels (copy-on-write), so this is cheap
        let snap = doc.clone();
        let base = dir.join("base.snap");
        let writing = Writing::spawn(true, move || {
            let encoded = snapshot::Encoded::new(&snap, None)
                .and_then(|e| e.check_readable(&snap).map(|()| e))
                .map_err(encode_error)?;
            write_snapshot(&base, &encoded)
        });
        Ok(Session {
            dir,
            journal,
            _lock: lock,
            entries: 0,
            bytes: 0,
            since_checkpoint: 0,
            last_checkpoint: Instant::now(),
            writing: Some(writing),
            key_offset: 0,
            steps: Steps {
                top: Top::Unknown,
                ..Steps::default()
            },
            rebased: false,
            held: None,
            base_error: None,
            checkpoint_failed: None,
            failed: None,
        })
    }

    /// Continue recording an ended session whose whole journal was just
    /// replayed (after recovering it, or reopening the file it last saved),
    /// so its history stays one piece.
    pub fn resume(dir: &Path) -> Result<Session> {
        Self::resume_inner(dir, false, None)
    }

    /// Like [`Self::resume`], but only if the journal is still what it was at
    /// `stamp`. Take the stamp *before* replaying: without the lock another
    /// program can continue the session in between, and lines recorded on the
    /// older document would then follow lines it never saw.
    pub fn resume_unchanged(dir: &Path, stamp: &Stamp) -> Result<Session> {
        Self::resume_inner(dir, false, Some(stamp))
    }

    /// Claim a crash for recovery, checking the closed marker under the
    /// same lock that protects subsequent replay and appends.
    pub fn resume_crashed(dir: &Path) -> Result<Session> {
        Self::resume_inner(dir, true, None)
    }

    fn resume_inner(dir: &Path, crashed_only: bool, stamp: Option<&Stamp>) -> Result<Session> {
        let lock = take_lock(&dir.join("lock"))
            .map_err(|_| Error::Unsupported("the session is still in use".into()))?;
        // Before anything below changes the file.
        if let Some(stamp) = stamp
            && Stamp::of(dir)? != *stamp
        {
            return Err(Error::Unsupported("the session has changed".into()));
        }
        if crashed_only && dir.join("closed").exists() {
            return Err(Error::Unsupported("the session was already closed".into()));
        }
        // drop a line cut short by the crash, so new lines start cleanly
        let journal_path = dir.join("journal.jsonl");
        let Journal {
            entries: log,
            valid_bytes,
            damaged,
        } = journal_prefix(File::open(&journal_path)?)?;
        // Never cut the lines after a damaged one: they are the only copy.
        // The recovered document continues in a new session instead
        // ([`retire`] this one).
        if let Some(line) = damaged {
            return Err(Error::Unsupported(format!(
                "the journal is damaged at line {line}"
            )));
        }
        if checkpoint_ahead(dir, log.len()) {
            return Err(Error::Unsupported(
                "the journal ends before its checkpoint".into(),
            ));
        }
        // It was recovered from the checkpoint alone then. The next one
        // replaces that, and undoing across it needs the base.
        if !fs::read(dir.join("base.snap")).is_ok_and(|b| snapshot::looks_whole(&b)) {
            return Err(Error::Unsupported("the base snapshot is damaged".into()));
        }
        let entries = log.len();
        let checkpoint = checkpoint_entries(dir);
        let mut rebased = false;
        let mut steps = Steps {
            top: Top::Unknown,
            ..Steps::default()
        };
        for (i, e) in log.iter().enumerate() {
            rebased |= !steps.follow(e);
            if rebased && checkpoint == Some(i + 1) {
                steps.rebase();
            }
        }
        let batch_open = log
            .iter()
            .rev()
            .find_map(|e| match e {
                Entry::BeginBatch => Some(true),
                Entry::EndBatch => Some(false),
                _ => None,
            })
            .unwrap_or(false);
        let mut file = journal_options()
            .read(true)
            .write(true)
            .open(&journal_path)?;
        if file.metadata()?.len() != valid_bytes {
            file.set_len(valid_bytes)?;
        }
        finish_journal_line(&mut file)?;
        let bytes = file.metadata()?.len();
        let mut session = Session {
            dir: dir.to_path_buf(),
            journal: BufWriter::new(file),
            _lock: lock,
            entries,
            bytes,
            since_checkpoint: 0,
            last_checkpoint: Instant::now(),
            writing: None,
            steps,
            rebased,
            held: None,
            base_error: None,
            checkpoint_failed: None,
            failed: None,
            key_offset: (entries as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15),
        };
        if batch_open {
            session.record(&Entry::EndBatch)?;
        }
        if dir.join("closed").exists() {
            fs::remove_file(dir.join("closed"))?;
        }
        Ok(session)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// A file in the session folder for undo records moved out of memory
    /// ([`sumi_core::Editor::set_spill`]). It exists only while the program
    /// runs (deleted when its handle closes, also after a crash): recovery
    /// uses the journal, not this file.
    pub fn spill_file(&self) -> Result<SpillFile> {
        let path = self.dir.join("spill.bin");
        // As in write_atomic: never truncate whatever an old name links to.
        let _ = fs::remove_file(&path);
        let mut o = OpenOptions::new();
        o.read(true).write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
            o.custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
        }
        let file = o.open(&path)?;
        #[cfg(not(windows))]
        let _ = fs::remove_file(&path);
        Ok(SpillFile {
            file,
            index: Vec::new(),
            free: Default::default(),
            end: 0,
        })
    }

    /// Journal lines recorded so far.
    pub fn entries(&self) -> usize {
        self.entries
    }

    /// Append one change to the journal (flushed at once, so a crash right
    /// after loses nothing).
    pub fn record(&mut self, e: &Entry) -> Result<()> {
        // In a continued session the last step before the crash can have the
        // same merge key as the first one after it. The recovered editor does
        // not fold the two (see `run`), so replaying must not either: the
        // keys of a continued session are moved to a range of their own.
        let moved_key;
        let e = match e {
            Entry::Apply {
                cmd,
                merge: Some(k),
                author,
                batch,
            } if self.key_offset != 0 => {
                moved_key = Entry::Apply {
                    cmd: cmd.clone(),
                    merge: Some(k.wrapping_add(self.key_offset)),
                    author: *author,
                    batch: *batch,
                };
                &moved_key
            }
            e => e,
        };
        let mut line = serde_json::to_vec(e).map_err(|e| bad(e.to_string()))?;
        line.push(b'\n');
        self.settle(false)?;
        // Also when only a held line failed, in a call that cannot report it.
        self.write_lines(b"")?;
        if !self.steps.follow(e) {
            self.rebased = true;
            let held = self.held.get_or_insert_default();
            held.uncovered.get_or_insert(held.lines.len());
        }
        let len = line.len() as u64;
        match &mut self.held {
            Some(held) => held.lines.extend(line),
            None => self.write_lines(&line)?,
        }
        self.bytes += len;
        self.entries += 1;
        self.since_checkpoint += 1;
        Ok(())
    }

    /// After an error the journal takes no more lines: part of this one may
    /// be in the file, and the next would be glued to it. That would make a
    /// damaged line in the middle instead of a cut last one, which recovery
    /// simply leaves out.
    fn write_lines(&mut self, lines: &[u8]) -> Result<()> {
        if let Some(e) = &self.failed {
            return Err(Error::Unsupported(format!("the journal stopped: {e}")));
        }
        let written = self
            .journal
            .write_all(lines)
            .and_then(|()| self.journal.flush());
        if let Err(e) = &written {
            self.failed = Some(e.to_string());
        }
        Ok(written?)
    }

    /// Take the result of a snapshot that is finished (or `wait` for it),
    /// and write the lines that waited for it.
    fn settle(&mut self, wait: bool) -> Result<()> {
        let Some(writing) = self.writing.take_if(|w| wait || w.is_finished()) else {
            return Ok(());
        };
        let base = writing.base;
        let result = writing.join();
        if base {
            self.base_error = result.err();
            return Ok(());
        }
        if let Err(e) = result {
            // Recovery then only takes longer, unless lines wait for it.
            eprintln!("checkpoint not written: {e}");
            self.checkpoint_failed = Some(Instant::now());
            if let Some(held) = &mut self.held {
                held.uncovered = Some(0);
            }
            return Ok(());
        }
        self.checkpoint_failed = None;
        if let Some(held) = self.held.take() {
            let covered = held.uncovered.unwrap_or(held.lines.len());
            let (ready, rest) = held.lines.split_at(covered);
            self.write_lines(ready)?;
            if !rest.is_empty() {
                self.held = Some(Held {
                    lines: rest.to_vec(),
                    uncovered: Some(0),
                });
            }
        }
        Ok(())
    }

    /// The document was saved to `path`: note it (and that the session now
    /// belongs to that file).
    pub fn saved(&mut self, path: &Path) -> Result<()> {
        let size = fs::metadata(path).map_or(0, |m| m.len());
        self.record(&Entry::Saved {
            path: path.to_string_lossy().into_owned(),
            size,
            mtime: mtime_ms(path),
        })?;
        let meta_path = self.dir.join("meta.json");
        let mut meta: Meta = fs::read(&meta_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        meta.file = Some(path.to_string_lossy().into_owned());
        let line = self.entries;
        meta.saved = content(path)
            .ok()
            .map(|(_, crc)| SavedContent { line, crc });
        write_atomic(
            &meta_path,
            &serde_json::to_vec(&meta).map_err(|e| bad(e.to_string()))?,
        )?;
        Ok(())
    }

    /// `from` (the document's file or a folder above it) was renamed to
    /// `to`: note it, so the session stays linked to its saved file
    /// without counting later edits as saved.
    pub fn moved(&mut self, from: &Path, to: &Path) -> Result<()> {
        if !self.refers_to(from) {
            return Ok(());
        }
        self.record(&Entry::Moved {
            from: from.to_string_lossy().into_owned(),
            to: to.to_string_lossy().into_owned(),
        })?;
        retarget_meta(&self.dir, from, to)
    }

    /// Whether the session's file or one of its saves is at or under `path`.
    fn refers_to(&self, path: &Path) -> bool {
        refers_to(&self.dir, path)
    }

    /// Whether a checkpoint is due: some changes since the last one, and
    /// either many changes or a few minutes; or at once when lines wait for
    /// it ([`Held`]). After a failed one, not again for a while.
    pub fn checkpoint_due(&self) -> bool {
        let waiting = self.held.as_ref().is_some_and(|h| h.uncovered.is_some());
        let retry = Duration::from_secs(10);
        self.since_checkpoint > 0
            && (waiting
                || self.since_checkpoint >= 200
                || self.last_checkpoint.elapsed() >= Duration::from_secs(180))
            && self.checkpoint_failed.is_none_or(|t| t.elapsed() >= retry)
            && self.writing.as_ref().is_none_or(|h| h.is_finished())
    }

    /// Write a checkpoint of `doc` (the state after all journal lines so
    /// far) in the background. The journal is synced to disk first: after a
    /// power loss it must not end before a checkpoint that survived.
    pub fn checkpoint(&mut self, doc: &Document) {
        // A journal error here comes back with the next `record`.
        let _ = self.settle(false);
        if self.writing.is_some() {
            return;
        }
        let snap = doc.clone();
        let end = snapshot::JournalEnd {
            entries: self.entries,
            bytes: Some(self.bytes),
        };
        let dir = self.dir.clone();
        self.since_checkpoint = 0;
        self.last_checkpoint = Instant::now();
        if self.rebased {
            // The base no longer helps, and this file replaces the last
            // checkpoint: an undo that crosses it has to wait for the next.
            self.steps.rebase();
            if let Some(held) = &mut self.held {
                held.uncovered = None;
            }
        }
        let journal = self.journal.get_ref().try_clone();
        self.writing = Some(Writing::spawn(false, move || {
            journal?.sync_data()?;
            let encoded = snapshot::Encoded::new(&snap, Some(end))
                .and_then(|e| e.check_readable(&snap).map(|()| e))
                .map_err(encode_error)?;
            write_snapshot(&dir.join("checkpoint.snap"), &encoded)
        }));
    }

    /// The error of a finished background write of the base snapshot: the
    /// session then cannot be recovered. A failed checkpoint only makes
    /// recovery slower (it replays from the base), so it is not reported.
    pub fn take_write_error(&mut self) -> Option<std::io::Error> {
        // A journal error here comes back with the next `record`.
        let _ = self.settle(false);
        self.base_error.take()
    }

    /// Wait for background writing (tests, shutdown) and return what
    /// [`Self::take_write_error`] would.
    pub fn wait(&mut self) -> Option<std::io::Error> {
        let _ = self.settle(true);
        self.base_error.take()
    }

    /// The session ended normally (its document was saved, discarded or
    /// replaced). It stays on disk for the retention period. Lines that still
    /// wait for a checkpoint are left out: the journal then ends at an
    /// earlier state, but one that can be replayed.
    pub fn close(mut self) {
        self.wait();
        let _ = self.journal.flush();
        let _ = fs::write(self.dir.join("closed"), b"");
    }
}

impl Drop for Session {
    /// Keep the lock until the snapshot being written is done. The folder can
    /// be resumed as soon as the lock is free, and two writers would share
    /// one temporary file.
    fn drop(&mut self) {
        if let Some(writing) = self.writing.take() {
            let _ = writing.join();
        }
    }
}

/// SAI 2's recovery-list status column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// 未保存: changed after the last save, or never saved.
    #[default]
    Unsaved,
    /// 已保存: the last save is the latest state.
    Saved,
    /// 保存位置无效: the last save was `.sai2` but that file changed since.
    Unlinked,
    /// 工作中: still being recorded.
    Working,
    /// 强制退出: its program ended without closing it.
    Crashed,
}

/// SAI 2's recovery-list protection column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Protection {
    /// 删除目标: deleted after the unlinked retention period.
    #[default]
    None,
    /// 部分锁定: history up to the linked save is kept; the rest is not.
    Part,
    /// 锁定.
    All,
}

/// What a journal says about its link to a saved `.sai2` file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Link {
    /// Journal lines up to and including the last save, when that save was
    /// a `.sai2` file that still has the saved size and modification time.
    pub saved_line: Option<usize>,
    /// The last save (any format) is the latest state.
    pub at_save: bool,
    /// The last save was `.sai2`, but the file no longer matches it.
    pub broken: bool,
}

impl Link {
    /// Check whether the journal's last save still links it to a `.sai2` file.
    pub fn of(journal: &[Entry]) -> Link {
        let Some((last, path, size, mtime)) =
            journal.iter().enumerate().rev().find_map(|(i, e)| match e {
                Entry::Saved { path, size, mtime } => Some((i, path, *size, *mtime)),
                _ => None,
            })
        else {
            return Link::default();
        };
        let at_save = !journal[last + 1..]
            .iter()
            .any(|e| matches!(e, Entry::Apply { .. } | Entry::Undo | Entry::Redo));
        let path = path_after_moves(journal, last, path);
        let path = path.as_path();
        let sai2 = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("sai2"));
        let intact = fs::metadata(path).is_ok_and(|m| m.len() == size) && mtime_ms(path) == mtime;
        Link {
            saved_line: (sai2 && intact).then_some(last + 1),
            at_save,
            broken: sai2 && !intact,
        }
    }

    /// The status and protection SAI shows for a session in this state.
    pub fn classify(self, alive: bool, closed: bool) -> (Status, Protection) {
        if !alive && !closed {
            // SAI 2 shows crashed projects as locked. Cleanup skips them because
            // they have no clean-exit flag.
            return (Status::Crashed, Protection::All);
        }
        let protection = match (self.saved_line, self.at_save) {
            (Some(_), true) => Protection::All,
            (Some(_), false) => Protection::Part,
            (None, _) => Protection::None,
        };
        let status = if alive {
            Status::Working
        } else if self.at_save && self.broken {
            Status::Unlinked
        } else if self.at_save {
            Status::Saved
        } else {
            Status::Unsaved
        };
        (status, protection)
    }
}

/// A session found on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub dir: PathBuf,
    /// The `.sai2` file it was opened from or last saved to.
    pub file: Option<PathBuf>,
    /// Milliseconds since 1970.
    pub created: u64,
    pub updated: u64,
    /// Journal lines.
    pub entries: usize,
    /// Its program is still running.
    pub alive: bool,
    /// It ended normally.
    pub closed: bool,
    /// Ended without closing: the program crashed or was killed.
    pub crashed: bool,
    /// Kept even when the retention period expires (sumi's manual marker).
    pub protected: bool,
    /// SAI's status column (from the journal when it was read).
    pub status: Status,
    /// The journal's link to its saved file (default when not read).
    pub link: Link,
    /// The journal could not be read from this line on (counted from 1; 0
    /// when it could not be read at all), or it ends before this line while
    /// the checkpoint was made after it. Only the lines before it can be
    /// recovered, or the checkpoint. `None` when it was read whole or not
    /// read.
    pub damaged: Option<usize>,
}

impl SessionInfo {
    /// Listing and reopening must agree even when a checkpoint outlived
    /// some of the journal, or a partial deletion took the whole journal.
    fn describe(&mut self, journal: Option<&Journal>) {
        let Some(j) = journal else {
            self.damaged = Some(0);
            return;
        };
        self.entries = j.entries.len();
        self.link = Link::of(&j.entries);
        self.status = self.link.classify(self.alive, self.closed).0;
        self.damaged = j
            .damaged
            .or_else(|| checkpoint_ahead(&self.dir, self.entries).then_some(self.entries + 1));
    }

    fn details(mut self) -> Self {
        let journal = self
            .dir
            .join("journal.jsonl")
            .exists()
            .then(|| read_whole_journal(&self.dir).ok())
            .flatten();
        self.describe(journal.as_ref());
        self
    }

    /// SAI's protection column; the manual marker locks everything.
    pub fn protection(&self) -> Protection {
        if self.protected {
            Protection::All
        } else {
            self.link.classify(self.alive, self.closed).1
        }
    }
}

/// The commands of a journal that could be read.
fn read_journal(dir: &Path) -> Result<Vec<Entry>> {
    Ok(read_whole_journal(dir)?.entries)
}

#[cfg(test)]
thread_local! {
    static WHOLE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn read_whole_journal(dir: &Path) -> Result<Journal> {
    #[cfg(test)]
    WHOLE_READS.set(WHOLE_READS.get() + 1);
    match File::open(dir.join("journal.jsonl")) {
        Ok(f) => journal_prefix(f),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Journal::default()),
        Err(e) => Err(e.into()),
    }
}

/// Leave the writer at the end of a complete, newline-delimited journal.
fn finish_journal_line(file: &mut File) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            file.write_all(b"\n")?;
        }
    }
    Ok(())
}

/// What could be read of a journal.
#[derive(Default)]
struct Journal {
    entries: Vec<Entry>,
    /// The length of the lines that were read.
    valid_bytes: u64,
    /// The line (counted from 1) where reading stopped because it could not
    /// be parsed and more followed it.
    damaged: Option<usize>,
}

/// A crash may cut the last command even inside a UTF-8 character.
fn journal_prefix(f: File) -> Result<Journal> {
    read_entries(BufReader::new(f), |_| true)
}

/// What replaying from a checkpoint needs to know of the lines before it.
#[derive(Default)]
struct Skipped {
    /// The newest undo step at the checkpoint.
    top: Top,
    /// The highest batch number used.
    batch: u64,
}

/// The number at the end of a command's line: `batch` is its last field.
fn batch_at_end(line: &[u8]) -> Option<u64> {
    const FIELD: &[u8] = b"\"batch\":";
    let line = line.trim_ascii_end().strip_suffix(b"}")?;
    let digits = line.iter().rev().take_while(|b| b.is_ascii_digit()).count();
    let (rest, digits) = line.split_at(line.len() - digits);
    rest.ends_with(FIELD)
        .then(|| std::str::from_utf8(digits).ok()?.parse().ok())?
}

/// Skip `lines` complete commands without parsing them, then read the rest
/// like [`read_entries`]. They end after `bytes` if the checkpoint says so.
/// Otherwise they are counted, and `None` also means that this cannot be done:
/// a damaged stretch may have taken line ends with it, and counting on would
/// replay from a wrong line.
fn read_entries_after(
    mut reader: impl BufRead,
    lines: usize,
    bytes: Option<u64>,
) -> Result<Option<(Journal, Skipped)>> {
    let (mut seen, mut offset, mut line) = (0, 0u64, Vec::new());
    let mut skipped = Skipped::default();
    // The last command, while it is still the newest step. Commands can be
    // long (every point of a stroke), so only that one is parsed.
    let mut newest: Option<Vec<u8>> = None;
    while bytes.map_or(seen < lines, |end| offset < end) {
        if reader.read_until(b'\n', &mut line)? == 0 || !line.ends_with(b"\n") {
            return Ok(None);
        }
        offset += line.len() as u64;
        if blanked(&line) && bytes.is_none() || bytes.is_some_and(|end| offset > end) {
            return Ok(None);
        }
        seen += 1;
        if line.starts_with(b"{\"e\":\"apply\"") {
            // Lines from before batches were recorded get a new number each.
            skipped.batch = batch_at_end(&line).map_or(skipped.batch + 1, |b| skipped.batch.max(b));
            let mut spare = newest.take().unwrap_or_default();
            std::mem::swap(&mut spare, &mut line);
            newest = Some(spare);
        } else if let Ok(e) = serde_json::from_slice::<Entry>(&line) {
            match e {
                Entry::Undo | Entry::Redo => {
                    newest = None;
                    skipped.top.follow(&e);
                }
                Entry::ClearRedo | Entry::RestoreRedo if newest.is_none() => {
                    skipped.top.follow(&e);
                }
                _ => {}
            }
        }
        line.clear();
    }
    if let Some(line) = newest {
        match serde_json::from_slice(&line) {
            Ok(e) => skipped.top.follow(&e),
            Err(_) => skipped.top = Top::Unknown,
        }
    }
    let mut rest = read_entries(reader, |_| true)?;
    rest.valid_bytes += offset;
    rest.damaged = rest.damaged.map(|n| n + lines);
    Ok(Some((rest, skipped)))
}

/// Whether something wiped the line. Sumi writes no empty lines, no spaces in
/// front, and no zeros (JSON escapes them).
fn blanked(line: &[u8]) -> bool {
    line.contains(&0) || line.first().is_none_or(u8::is_ascii_whitespace)
}

/// Read up to the first line that cannot be parsed. The commands after it
/// are left out too: they may depend on the lost one.
fn read_entries(mut reader: impl BufRead, keep: impl Fn(&Entry) -> bool) -> Result<Journal> {
    let mut journal = Journal::default();
    let mut line = Vec::new();
    let mut line_number = 0;
    while reader.read_until(b'\n', &mut line)? != 0 {
        line_number += 1;
        // An empty line has lost no command. Spaces are where one was wiped,
        // perhaps with its end, so that the next command follows them.
        // Leaving it out would replay the rest on a wrong state.
        let wiped = line.len() > 2 && line[0].is_ascii_whitespace();
        if wiped || !line.iter().all(u8::is_ascii_whitespace) {
            // Not JSON, so this is an error like any other.
            let command = if wiped { &b"\0"[..] } else { &line };
            match serde_json::from_slice(command) {
                Ok(entry) if keep(&entry) => journal.entries.push(entry),
                Ok(_) => {}
                // The unfinished last line of a crash, or the junk a power
                // loss can leave at the end: nothing after it is lost.
                Err(_) if !line.ends_with(b"\n") => break,
                Err(e) => {
                    eprintln!("journal damaged at line {line_number}: {e}");
                    journal.damaged = Some(line_number);
                    break;
                }
            }
        }
        journal.valid_bytes += line.len() as u64;
        line.clear();
    }
    Ok(journal)
}

/// Whether there is anything to recover from. Usually both are there; the
/// base alone is missing when writing it failed.
fn has_snapshot(dir: &Path) -> bool {
    ["base.snap", "checkpoint.snap"]
        .iter()
        .any(|name| dir.join(name).exists())
}

/// Every session under `root` that has a snapshot, newest first.
pub fn list(root: &Path) -> Vec<SessionInfo> {
    sessions(root, None)
        .into_iter()
        .map(|(s, _)| s.details())
        .collect()
}

/// The picker may be stale. Refresh the selected session's damage flag
/// before recovery without decoding every other session in the picker.
pub fn session_info(root: &Path, dir: &Path) -> Option<SessionInfo> {
    if dir.parent() != Some(root) {
        return None;
    }
    Some(inspect(dir.to_owned(), None)?.0.details())
}

/// Skip active and clean journals before reading their command payloads.
pub fn crashed(root: &Path) -> Vec<SessionInfo> {
    crashed_since(root, 0)
}

/// Apply the run marker before reading any commands. Only offered
/// sessions need exact entry counts and damage information.
pub fn crashed_since(root: &Path, since: u64) -> Vec<SessionInfo> {
    sessions(root, Some(since))
        .into_iter()
        .map(|(s, _)| s.details())
        .collect()
}

/// Count interrupted sessions from their metadata and live locks alone.
pub fn crashed_count(root: &Path) -> usize {
    sessions(root, Some(0)).len()
}

fn sessions(root: &Path, crashed_since: Option<u64>) -> Vec<(SessionInfo, Option<SavedContent>)> {
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<_> = rd
        .flatten()
        .filter_map(|e| inspect(e.path(), crashed_since))
        .collect();
    out.sort_by_key(|(s, _)| std::cmp::Reverse(s.updated));
    out
}

fn inspect(
    dir: PathBuf,
    crashed_since: Option<u64>,
) -> Option<(SessionInfo, Option<SavedContent>)> {
    if !is_session_dir(&dir) || !has_snapshot(&dir) {
        return None;
    }
    let meta: Meta = fs::read(dir.join("meta.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let updated = mtime_ms(&dir.join("journal.jsonl")).max(meta.created);
    let closed = dir.join("closed").exists();
    if crashed_since.is_some_and(|since| closed || updated < since) {
        return None;
    }
    let alive = in_use(&dir.join("lock"));
    if crashed_since.is_some() && alive {
        return None;
    }
    let link = Link::default();
    Some((
        SessionInfo {
            file: meta.file.map(PathBuf::from),
            created: meta.created,
            updated,
            entries: 0,
            alive,
            closed,
            crashed: !alive && !closed,
            protected: is_protected(&dir),
            status: link.classify(alive, closed).0,
            link,
            damaged: None,
            dir,
        },
        meta.saved,
    ))
}

/// How much of a session to bring back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replay {
    /// From the base snapshot: the whole undo history (slower). When that
    /// does not lead to the end, from the latest checkpoint.
    Full,
    /// From the latest checkpoint when there is one: only the history
    /// after it, unless undo or redo needs the earlier history.
    Fast,
    /// From the base snapshot up to (and with) journal line `n`.
    Upto(usize),
}

/// What a journal says about folding the next command into the newest undo
/// step ([`Editor::apply_merging`]): a slider drag records one command per
/// change, but is one step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Top {
    /// Nothing folds into it (no merge key, or it was redone).
    #[default]
    New,
    /// Made with this merge key.
    Key(u64),
    /// Uncovered by an undo. Nothing folds into it while there is a redo.
    Undone,
    /// A command with the right key would fold, but which key that is was not
    /// followed: the step was uncovered and the redo is gone, or it is from
    /// before the session.
    Unknown,
}

impl Top {
    /// Whether the command `e` is, or may be, folded into the step.
    fn folds(self, e: &Entry) -> bool {
        let Entry::Apply { merge: Some(k), .. } = e else {
            return false;
        };
        match self {
            Top::Key(key) => key == *k,
            Top::Unknown => true,
            Top::New | Top::Undone => false,
        }
    }

    fn follow(&mut self, e: &Entry) {
        *self = match e {
            Entry::Apply { merge, .. } => merge.map_or(Top::New, Top::Key),
            Entry::Undo => Top::Undone,
            Entry::Redo => Top::New,
            Entry::ClearRedo | Entry::RestoreRedo if *self == Top::Undone => Top::Unknown,
            _ => return,
        };
    }
}

/// One step of [`Steps`]: its batch, and which batch from the bottom that is.
type Step = (Option<u64>, usize);

/// Follows a journal without applying it: the undo and redo stacks an editor
/// has that starts at a snapshot and replays the lines after it. It mirrors
/// what [`Editor`] does with its stacks (a change there must be made here
/// too), except that a command which *may* have been folded into the step
/// before it always counts as folded. So it never claims more steps than
/// there are.
#[derive(Clone, Debug, Default)]
struct Steps {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The redo stack set aside by the first change of a batch.
    stash: Option<Vec<Step>>,
    in_batch: bool,
    top: Top,
    /// The highest batch number so far, and the history limit that keeps
    /// every step which was undone.
    highest: usize,
    limit: usize,
}

impl Steps {
    /// Follow one journal line. False when it undoes or redoes a step that
    /// is not on the stack: one from before the snapshot.
    fn follow(&mut self, e: &Entry) -> bool {
        let mut known = true;
        match e {
            Entry::Apply { batch, .. } => {
                if !self.top.folds(e) {
                    let (last, height) = self.undo.last().copied().unwrap_or_default();
                    let same = batch.is_some() && *batch == last;
                    let height = height + usize::from(!same);
                    self.undo.push((*batch, height));
                    self.highest = self.highest.max(height);
                }
                let redo = std::mem::take(&mut self.redo);
                if self.in_batch && self.stash.is_none() {
                    self.stash = Some(redo);
                }
            }
            Entry::Undo => match self.undo.pop() {
                Some(step) => {
                    // The limit counts batches from the newest step down.
                    self.limit = self.limit.max(self.highest + 1 - step.1);
                    self.redo.push(step);
                }
                None => known = false,
            },
            Entry::Redo => match self.redo.pop() {
                Some(step) => self.undo.push(step),
                None => known = false,
            },
            Entry::ClearRedo => {
                self.redo.clear();
                self.stash = None;
            }
            Entry::RestoreRedo => self.redo = self.stash.take().unwrap_or_default(),
            Entry::BeginBatch => self.in_batch = true,
            Entry::EndBatch => {
                self.in_batch = false;
                self.stash = None;
            }
            Entry::Saved { .. } | Entry::Moved { .. } => {}
        }
        self.top.follow(e);
        known
    }

    /// Start counting from a checkpoint made now.
    fn rebase(&mut self) {
        *self = Steps {
            top: self.top,
            in_batch: self.in_batch,
            ..Steps::default()
        };
    }

    /// The history limit under which every undo of `journal` still finds its
    /// step. The limit is a setting of the window (up to 100000) and is not
    /// in the journal: replaying with the default of 200 would drop steps
    /// the recorded session went on to undo, and all of the recovery would
    /// fail. It may come out too large, which only costs memory.
    fn limit_for(journal: &[Entry]) -> usize {
        let mut steps = Steps::default();
        for e in journal {
            steps.follow(e);
        }
        steps.limit + 1
    }
}

/// Rebuild a session's document and history by replaying its journal.
pub fn replay(dir: &Path, how: Replay) -> Result<Editor> {
    replay_with(dir, how, |_| {})
}

/// Configure each replay attempt (e.g. its spill budget) before applying any edits.
///
/// When the files `how` asks for cannot give the latest state, the other
/// snapshot is tried before giving up: a checkpoint can hold what the base
/// can no longer reach, and the other way round. An error therefore means
/// that no snapshot leads to the end of the journal ([`recover`] then still
/// gives the furthest state).
pub fn replay_with(dir: &Path, how: Replay, configure: impl FnMut(&mut Editor)) -> Result<Editor> {
    let furthest = replay_furthest(dir, how, configure)?;
    match furthest.stopped {
        None => Ok(furthest.editor),
        Some(error) => Err(error),
    }
}

/// What [`recover`] brought back.
pub struct Recovered {
    pub editor: Editor,
    /// Why the last lines of the journal are missing from it, if they are.
    pub stopped: Option<Error>,
    /// The whole journal is in `editor`, from the base snapshot on, so
    /// [`Session::resume`] may continue it. Otherwise record it anew.
    pub whole: bool,
}

/// Bring back the latest state the files of a crashed session still lead to,
/// with as much history as that allows. Unlike [`replay`], this also returns
/// a state from before the end, and says so.
pub fn recover(dir: &Path, configure: impl FnMut(&mut Editor)) -> Result<Recovered> {
    let journal = read_whole_journal(dir)?;
    let ahead = checkpoint_ahead(dir, journal.entries.len());
    // Replaying the readable lines from the base would end before the
    // checkpoint: start from that one, although it has less history.
    let how = if ahead { Replay::Fast } else { Replay::Full };
    let furthest = replay_furthest(dir, how, configure)?;
    Ok(Recovered {
        whole: furthest.from_base && furthest.stopped.is_none() && journal.damaged.is_none(),
        editor: furthest.editor,
        stopped: furthest.stopped,
    })
}

/// A snapshot and the journal lines to replay on it.
struct Start {
    doc: Document,
    /// Journal lines the snapshot already contains.
    skip: usize,
    journal: Vec<Entry>,
    /// `None` for the base snapshot. For a checkpoint, what is known about
    /// the step its last line made, and the highest batch number so far.
    checkpoint: Option<Skipped>,
}

struct Furthest {
    editor: Editor,
    /// How many journal lines are in it.
    lines: usize,
    stopped: Option<Error>,
    from_base: bool,
}

fn base_start(dir: &Path, lines: usize) -> Result<Start> {
    let mut journal = read_journal(dir)?;
    journal.truncate(lines);
    let doc = read_snapshot(&dir.join("base.snap"))?.0;
    Ok(Start {
        doc,
        skip: 0,
        journal,
        checkpoint: None,
    })
}

fn read_snapshot(path: &Path) -> Result<(Document, Option<snapshot::JournalEnd>)> {
    let bytes = fs::read(path)?;
    snapshot::verify_check(&bytes)?;
    snapshot::decode_for_replay(&bytes)
}

/// `None` when there is no readable checkpoint.
fn checkpoint_start(dir: &Path) -> Option<Start> {
    let (doc, end) = read_snapshot(&dir.join("checkpoint.snap")).ok()?;
    let (entries, bytes) = match end {
        Some(end) => (end.entries, end.bytes),
        None => (separate_entries(dir)?, None),
    };
    // Only the lines after the checkpoint are parsed; the ones before it are
    // counted. A long journal costs little, and a damaged line before the
    // checkpoint does not matter.
    let after = File::open(dir.join("journal.jsonl"))
        .ok()
        .and_then(|f| read_entries_after(BufReader::new(f), entries, bytes).ok()?);
    // A journal that ends before the checkpoint (it is not synced to disk
    // line by line, so a power loss can take its end) has nothing to add:
    // the checkpoint is then the latest state there is.
    let (journal, skipped) = after.map_or_else(Default::default, |(j, s)| (j.entries, s));
    Some(Start {
        doc,
        skip: entries,
        journal,
        checkpoint: Some(skipped),
    })
}

/// The entry count older versions kept beside the checkpoint.
fn separate_entries(dir: &Path) -> Option<usize> {
    let bytes = fs::read(dir.join("checkpoint.json")).ok()?;
    Some(
        serde_json::from_slice::<CheckpointInfo>(&bytes)
            .ok()?
            .entries,
    )
}

/// Whether the checkpoint was made after the last of the `lines` readable
/// journal lines. Such a session must not be continued: new lines would take
/// the place of the lost ones, and a later recovery would replay them on a
/// checkpoint they do not follow.
fn checkpoint_ahead(dir: &Path, lines: usize) -> bool {
    checkpoint_entries(dir).is_some_and(|entries| entries > lines)
}

/// How many journal lines the checkpoint contains, if there is one.
fn checkpoint_entries(dir: &Path) -> Option<usize> {
    let file = File::open(dir.join("checkpoint.snap")).ok()?;
    snapshot::journal_entries(file).or_else(|| separate_entries(dir))
}

fn replay_furthest(
    dir: &Path,
    how: Replay,
    mut configure: impl FnMut(&mut Editor),
) -> Result<Furthest> {
    // Sessions up to 1.1.2 did not hold back lines they could not replay
    // ([`Held`]). When nothing else leads to the end, theirs are replayed
    // from the base without being particular about folded steps.
    use Way::{Base, BaseLenient, Checkpoint};
    let ways: &[Way] = match how {
        Replay::Full => &[Base, Checkpoint, BaseLenient],
        Replay::Fast => &[Checkpoint, Base, BaseLenient],
        Replay::Upto(_) => &[BaseLenient],
    };
    let lines = match how {
        Replay::Upto(n) => n,
        _ => usize::MAX,
    };
    let mut best: Option<Furthest> = None;
    let mut unreadable = None;
    for &way in ways {
        let start = if way == Checkpoint {
            match checkpoint_start(dir) {
                Some(start) => start,
                None => continue,
            }
        } else {
            match base_start(dir, lines) {
                Ok(start) => start,
                Err(e) => {
                    unreadable = Some(e);
                    continue;
                }
            }
        };
        let result = run(start, way, &mut configure)?;
        if result.stopped.is_none() {
            return Ok(match best {
                // The readable part of a damaged journal ends before what the
                // checkpoint already gave. The damage itself is known from
                // the listing, and is no reason to refuse the later state.
                Some(best) if best.lines > result.lines => Furthest {
                    stopped: None,
                    ..best
                },
                _ => result,
            });
        }
        if best.as_ref().is_none_or(|b| b.lines < result.lines) {
            best = Some(result);
        }
    }
    best.ok_or_else(|| unreadable.unwrap_or_else(|| bad("the session has no snapshot")))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Base,
    BaseLenient,
    Checkpoint,
}

/// Apply the lines of `start` until the end or the first that fails.
fn run(start: Start, way: Way, configure: &mut impl FnMut(&mut Editor)) -> Result<Furthest> {
    let Start {
        doc,
        skip,
        journal,
        checkpoint,
    } = start;
    let from_base = checkpoint.is_none();
    let mut ed = Editor::new(doc);
    configure(&mut ed);
    let limit = ed.history_limit;
    ed.history_limit = limit.max(Steps::limit_for(&journal));
    if let Some(skipped) = &checkpoint
        && skipped.batch > 0
    {
        // Numbers up to this one are taken by the skipped lines. A tagged
        // command reserves its number even when it fails, as this one must:
        // ids are handed out from below, and never reach the last.
        let taken = Command::DeleteLayer { layer: u32::MAX };
        let _ = ed.apply_tagged(taken, None, Default::default(), skipped.batch);
    }
    // An undo can reach a step from before the snapshot. Usually the editor
    // then says so, but not when the newest step is the rest of a drag the
    // snapshot split: undoing it succeeds, and goes back to the snapshot
    // instead of to before the drag.
    let mut steps = (way != Way::BaseLenient).then(|| Steps {
        top: checkpoint.map_or(Top::Unknown, |skipped| skipped.top),
        ..Steps::default()
    });
    let mut top = steps.as_ref().map_or(Top::New, |s| s.top);
    let mut lines = skip;
    let mut stopped = None;
    for e in journal {
        top.follow(&e);
        let reaches = steps.as_mut().is_none_or(|s| s.follow(&e));
        let result = if reaches {
            replay_entry(&mut ed, e).map_err(|e| e.to_string())
        } else {
            Err("the step is from before the snapshot".into())
        };
        if let Err(err) = result {
            stopped = Some(Error::Unsupported(format!(
                "replaying journal line {} failed: {err}",
                lines + 1
            )));
            break;
        }
        lines += 1;
    }
    // A crash may have interrupted a batch before its final journal marker.
    ed.end_history_batch();
    // Merge keys name a layer and a property, so the next drag of the same
    // slider has the key of the last one before the crash. Redone steps have
    // no key: after this, new edits never fold into recovered steps. The
    // journal does its part in [`Session::record`].
    if top != Top::New && ed.can_undo() {
        ed.undo()
            .and_then(|_| ed.redo())
            .map_err(|e| Error::Unsupported(e.to_string()))?;
    }
    // The next edit (or the caller, with its own setting) drops the rest.
    ed.history_limit = limit;
    Ok(Furthest {
        editor: ed,
        lines,
        stopped,
        from_base,
    })
}

fn replay_entry(ed: &mut Editor, e: Entry) -> sumi_core::Result<()> {
    match e {
        Entry::Apply {
            cmd,
            merge,
            author,
            batch,
        } => match (batch, merge) {
            (Some(batch), _) => ed.apply_tagged(cmd, merge, author, batch).map(|_| ()),
            (None, Some(k)) => ed.apply_merging(cmd, k).map(|_| ()),
            (None, None) => ed.apply(cmd).map(|_| ()),
        },
        Entry::Undo => ed.undo().map(|_| ()),
        Entry::Redo => ed.redo().map(|_| ()),
        Entry::ClearRedo => {
            ed.clear_redo();
            Ok(())
        }
        Entry::RestoreRedo => {
            ed.restore_redo();
            Ok(())
        }
        Entry::BeginBatch => {
            ed.begin_history_batch();
            Ok(())
        }
        Entry::EndBatch => {
            ed.end_history_batch();
            Ok(())
        }
        Entry::Saved { .. } | Entry::Moved { .. } => Ok(()),
    }
}

/// `from` (a file or folder) was renamed to `to`: note it in every ended
/// session under `root` that was opened from or saved to a path at or under
/// `from` (running sessions are told through [`Session::moved`]). Sessions
/// in use by another program, or whose journal ends in a line cut short by
/// a crash, are left as they are. Returns how many were updated.
pub fn moved(root: &Path, from: &Path, to: &Path) -> usize {
    session_roots(root)
        .into_iter()
        .map(|(dir, _)| moved_in(&dir, from, to))
        .sum()
}

fn moved_in(root: &Path, from: &Path, to: &Path) -> usize {
    let Ok(dirs) = fs::read_dir(root) else {
        return 0;
    };
    let mut count = 0;
    for dir in dirs.filter_map(|e| e.ok().map(|e| e.path())) {
        if !is_session_dir(&dir) || !refers_to(&dir, from) {
            continue;
        }
        let Ok(_lock) = take_lock(&dir.join("lock")) else {
            continue;
        };
        let journal_path = dir.join("journal.jsonl");
        let whole = File::open(&journal_path)
            .ok()
            .and_then(|f| {
                let len = f.metadata().ok()?.len();
                let journal = journal_prefix(f).ok()?;
                // One more line could make a journal that lost its end look
                // as long as its checkpoint says.
                Some(journal.valid_bytes == len && !checkpoint_ahead(&dir, journal.entries.len()))
            })
            .unwrap_or(false);
        if !whole {
            continue;
        }
        let line = serde_json::to_string(&Entry::Moved {
            from: from.to_string_lossy().into_owned(),
            to: to.to_string_lossy().into_owned(),
        });
        let written = line.map_err(|e| bad(e.to_string())).and_then(|line| {
            let mut f = OpenOptions::new()
                .read(true)
                .append(true)
                .open(&journal_path)?;
            finish_journal_line(&mut f)?;
            f.write_all(format!("{line}\n").as_bytes())?;
            retarget_meta(&dir, from, to)
        });
        if written.is_ok() {
            count += 1;
        }
    }
    count
}

/// Whether the session in `dir` was opened from, or saved to, a path at or
/// under `path`.
fn refers_to(dir: &Path, path: &Path) -> bool {
    let meta: Option<Meta> = fs::read(dir.join("meta.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    if meta
        .and_then(|m| m.file)
        .is_some_and(|f| strip_base(Path::new(&f), path).is_some())
    {
        return true;
    }
    read_journal(dir).is_ok_and(|j| {
        j.iter().enumerate().any(|(i, e)| match e {
            Entry::Saved { path: p, .. } => strip_base(&path_after_moves(&j, i, p), path).is_some(),
            _ => false,
        })
    })
}

/// Point `meta.json`'s file at its new place after a rename.
fn retarget_meta(dir: &Path, from: &Path, to: &Path) -> Result<()> {
    let meta_path = dir.join("meta.json");
    let Some(mut meta) = fs::read(&meta_path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Meta>(&b).ok())
    else {
        return Ok(());
    };
    let Some(moved) = meta
        .file
        .as_deref()
        .and_then(|f| moved_path(Path::new(f), from, to))
    else {
        return Ok(());
    };
    meta.file = Some(moved.to_string_lossy().into_owned());
    write_atomic(
        &meta_path,
        &serde_json::to_vec(&meta).map_err(|e| bad(e.to_string()))?,
    )?;
    Ok(())
}

/// The latest session that saved `path` while it still has the size and
/// modification time it has now (so the file is exactly what the session
/// saved), and the journal line of that save.
pub fn find_saved(root: &Path, path: &Path) -> Option<(SessionInfo, usize)> {
    find_saved_for_reopen(root, path).map(|(session, line, _)| (session, line))
}

/// Also select the replay range. A save followed only by renames can resume
/// the whole session, including its undo stack.
pub fn find_saved_for_reopen(root: &Path, path: &Path) -> Option<(SessionInfo, usize, Replay)> {
    let size = fs::metadata(path).ok()?.len();
    let mtime = mtime_ms(path);
    // The file name alone is only a hint: a rename may be journalled
    // before meta.json is replaced. A recorded checksum, on the other
    // hand, was always required to match, even after a rename.
    let crc = std::cell::OnceCell::new();
    for (mut s, saved) in sessions(root, None) {
        if s.alive {
            continue;
        }
        if let Some(save) = &saved
            && *crc.get_or_init(|| content(path).ok().map(|(_, crc)| crc)) != Some(save.crc)
        {
            continue;
        }
        if (saved.is_none() || s.file.as_deref() != Some(path))
            && !may_have_save(&s.dir, path, size, mtime)
                .unwrap_or_else(|e| e.kind() != std::io::ErrorKind::NotFound)
        {
            continue;
        }
        let Ok(journal) = read_whole_journal(&s.dir) else {
            continue;
        };
        let j = &journal.entries;
        let hit = j.iter().enumerate().rev().find_map(|(i, e)| match e {
            Entry::Saved {
                path: p,
                size: sz,
                mtime: mt,
            } if *sz == size
                && *mt == mtime
                && strip_base(&path_after_moves(j, i, p), path)
                    .is_some_and(|rest| rest.as_os_str().is_empty()) =>
            {
                Some(i + 1)
            }
            _ => None,
        });
        if let Some(n) = hit
            && saved.is_none_or(|save| save.line == n)
        {
            s.describe(Some(&journal));
            let mode = if j[n..]
                .iter()
                .all(|entry| matches!(entry, Entry::Moved { .. }))
            {
                Replay::Full
            } else {
                Replay::Upto(n)
            };
            return Some((s, n, mode));
        }
    }
    None
}

/// Missing checksum or a different file name. Skip the potentially huge
/// command lines by tag. An unfamiliar layout gets the ordinary parser.
/// This can only rule a session out: damage or a later rename may change
/// what a prospective match means.
fn may_have_save(dir: &Path, target: &Path, size: u64, mtime: u64) -> std::io::Result<bool> {
    let mut paths = Vec::<PathBuf>::new();
    let mut reader = BufReader::new(File::open(dir.join("journal.jsonl"))?);
    let mut line = Vec::new();
    while !reader.fill_buf()?.is_empty() {
        if reader.fill_buf()?.starts_with(br#"{"e":"apply""#) {
            reader.skip_until(b'\n')?;
            continue;
        }
        line.clear();
        reader.read_until(b'\n', &mut line)?;
        match serde_json::from_slice(&line) {
            Ok(Entry::Saved {
                path,
                size: sz,
                mtime: mt,
            }) if sz == size && mt == mtime => {
                paths.push(path.into());
            }
            Ok(Entry::Moved { from, to }) => {
                for path in &mut paths {
                    if let Some(new) = moved_path(path, Path::new(&from), Path::new(&to)) {
                        *path = new;
                    }
                }
            }
            _ => continue,
        }
        // Consider every prefix. An unreadable command could make a
        // subsequent move invisible to the real reader.
        if paths
            .iter()
            .any(|p| strip_base(p, target).is_some_and(|rest| rest.as_os_str().is_empty()))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// An intact final save (possibly followed by renames) cannot need
/// trimming. Any damage earlier would also force cleanup to keep it.
/// Use only complete lines from a bounded suffix. Never authorize a
/// deletion or truncation from this shortcut: that needs the full parser.
fn ends_linked(dir: &Path) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = File::open(dir.join("journal.jsonl"))?;
    let len = file.metadata()?.len();
    let mut tail = [0; 8192];
    let n = len.min(tail.len() as u64) as usize;
    file.seek(SeekFrom::Start(len - n as u64))?;
    file.read_exact(&mut tail[..n])?;
    let mut lines = tail[..n].split(|&b| b == b'\n');
    if len > n as u64 {
        lines.next();
    }
    let mut suffix = Vec::new();
    for line in lines.rev().filter(|l| !l.is_empty()) {
        if line[0].is_ascii_whitespace() {
            return Ok(false);
        }
        match serde_json::from_slice(line) {
            Ok(e @ Entry::Moved { .. }) => suffix.push(e),
            Ok(e @ Entry::Saved { .. }) => {
                suffix.push(e);
                suffix.reverse();
                return Ok(Link::of(&suffix).saved_line.is_some());
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

/// Clean up ended sessions by their protection (see the module docs):
/// deletion targets older than `without_file` are deleted; partly locked
/// sessions older than `without_file` lose the journal after their linked
/// save; linked sessions older than `with_file` are deleted. Running,
/// crashed and manually protected sessions are kept. Returns how many
/// sessions were deleted or cut.
pub fn prune(root: &Path, with_file: Duration, without_file: Duration) -> usize {
    prune_with(root, with_file, without_file, true)
}

fn prune_with(
    root: &Path,
    with_file: Duration,
    without_file: Duration,
    keep_crashed: bool,
) -> usize {
    let now = now_ms();
    let with_file = with_file.as_millis() as u64;
    let without_file = without_file.as_millis() as u64;
    let mut n = 0;
    for (s, _) in sessions(root, None) {
        if s.alive || (s.crashed && keep_crashed) || s.protected {
            continue;
        }
        let age = now.saturating_sub(s.updated);
        if age <= with_file.min(without_file) {
            continue;
        }
        if age <= with_file && ends_linked(&s.dir).unwrap_or(false) {
            continue;
        }
        let link = match read_whole_journal(&s.dir) {
            // Kept for the user to recover what can be, or delete.
            Ok(journal) if journal.damaged.is_some() => {
                eprintln!(
                    "skipped history cleanup: the journal of {} is damaged",
                    s.dir.display()
                );
                continue;
            }
            Ok(journal) => Link::of(&journal.entries),
            Err(err) => {
                eprintln!(
                    "skipped history cleanup: can't read the journal of {}: {err}",
                    s.dir.display()
                );
                continue;
            }
        };
        let unchanged = || eligible_under_lock(&s, keep_crashed);
        let done = match (link.classify(false, true).1, link.saved_line) {
            (Protection::None, _) => {
                age > without_file && remove_inactive(&s.dir, unchanged).is_ok()
            }
            _ if age > with_file => remove_inactive(&s.dir, unchanged).is_ok(),
            (Protection::Part, Some(line)) => {
                age > without_file && truncate_inactive(&s, line, keep_crashed).is_ok()
            }
            _ => false,
        };
        n += usize::from(done);
    }
    // folders that never got a snapshot (crashed at once) and are old
    if let Ok(rd) = fs::read_dir(root) {
        for e in rd.flatten() {
            let d = e.path();
            // Checked before take_lock, which would create a lock file.
            if is_session_dir(&d)
                && !has_snapshot(&d)
                && now.saturating_sub(mtime_ms(&d)) > without_file
                && remove_inactive(&d, || !is_protected(&d) && !has_snapshot(&d)).is_ok()
            {
                n += 1;
            }
        }
    }
    n
}

/// Mark an ended session as closed, keeping all its files: a damaged one
/// whose document was recovered into a new session (it cannot be resumed),
/// so it is no longer offered as a crash.
pub fn retire(dir: &Path) -> Result<()> {
    if !is_session_dir(dir) || !only_session_files(dir) {
        return Err(Error::Unsupported("not a session directory".into()));
    }
    let _lock = take_lock(&dir.join("lock"))
        .map_err(|_| Error::Unsupported("the session is still in use".into()))?;
    fs::write(dir.join("closed"), b"")?;
    Ok(())
}

/// Delete one session (refused while it runs).
pub fn delete(info: &SessionInfo) -> Result<()> {
    remove_inactive(&info.dir, || true)
}

fn eligible_under_lock(session: &SessionInfo, keep_crashed: bool) -> bool {
    (!keep_crashed || session.dir.join("closed").is_file())
        && !is_protected(&session.dir)
        && mtime_ms(&session.dir.join("journal.jsonl")) <= session.updated
}

fn is_protected(dir: &Path) -> bool {
    // An unreadable marker must never make an expired session eligible.
    dir.join("protected").try_exists().unwrap_or(true)
}

/// Change retention for an ended session. The same lock serializes pruning,
/// resuming and marker changes, even when the picker holds an old listing.
pub fn set_protected(info: &SessionInfo, protected: bool) -> Result<()> {
    let dir = &info.dir;
    if !is_session_dir(dir) || !only_session_files(dir) {
        return Err(Error::Unsupported("not a session directory".into()));
    }
    let _lock = take_lock(&dir.join("lock"))
        .map_err(|_| Error::Unsupported("the session is still in use".into()))?;
    if !has_snapshot(dir) {
        return Err(Error::Unsupported("the session has changed".into()));
    }
    let marker = dir.join("protected");
    if protected {
        match File::create_new(&marker) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            result => drop(result?),
        }
    } else {
        match fs::remove_file(marker) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            result => result?,
        }
    }
    Ok(())
}

/// Open every file of a session (but the lock) for deletion, so that none can
/// turn out to be in use after others are gone. While the handles are open no
/// other program can open the files, except to delete them.
#[cfg(windows)]
fn claim_for_deletion(dir: &Path) -> std::io::Result<Vec<File>> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const FILE_SHARE_DELETE: u32 = 4;
    let mut claimed = Vec::new();
    for name in SESSION_FILES.iter().filter(|&&n| n != "lock") {
        let file = OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(FILE_SHARE_DELETE)
            .open(dir.join(name));
        match file {
            Ok(file) => claimed.push(file),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(claimed)
}

/// Elsewhere an open file does not keep others from deleting it.
#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
fn claim_for_deletion(_: &Path) -> std::io::Result<Vec<File>> {
    Ok(Vec::new())
}

/// Keep the exclusive lock through removal of every resumable file.
/// Another process may have claimed the session since list() returned.
fn remove_inactive(dir: &Path, still_eligible: impl FnOnce() -> bool) -> Result<()> {
    if !is_session_dir(dir) || !only_session_files(dir) {
        return Err(Error::Unsupported("not a session directory".into()));
    }
    let path = dir.join("lock");
    let lock =
        take_lock(&path).map_err(|_| Error::Unsupported("the session is still in use".into()))?;
    if !still_eligible() {
        return Err(Error::Unsupported("the session has changed".into()));
    }
    // All or nothing: another program (a backup, a virus scanner) may hold
    // one of the files, and deleting only the others would leave a session
    // that is listed but cannot be recovered.
    let claimed = claim_for_deletion(dir)?;
    // The snapshots first. Without them the rest is not listed as a session,
    // and the next cleanup takes it, should the program end in between.
    let snapshots = ["base.snap", "checkpoint.snap"];
    let others = SESSION_FILES
        .iter()
        .filter(|n| **n != "lock" && !snapshots.contains(n));
    for name in snapshots.iter().chain(others) {
        match fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            result => result?,
        }
    }
    drop(claimed);
    drop(lock);
    fs::remove_file(path)?;
    fs::remove_dir(dir)?;
    Ok(())
}

/// Keep the first `lines` entries and any subsequent renames, under the
/// same lock as [`remove_inactive`], keeping the journal's modification time
/// (the session's age). Checkpoints may lie past the cut, so they go too.
fn truncate_inactive(session: &SessionInfo, lines: usize, keep_crashed: bool) -> Result<()> {
    let dir = &session.dir;
    if !is_session_dir(dir) || !only_session_files(dir) {
        return Err(Error::Unsupported("not a session directory".into()));
    }
    let _lock = take_lock(&dir.join("lock"))
        .map_err(|_| Error::Unsupported("the session is still in use".into()))?;
    if !eligible_under_lock(session, keep_crashed) {
        return Err(Error::Unsupported("the session has changed".into()));
    }
    let path = dir.join("journal.jsonl");
    let mut reader = BufReader::new(File::open(&path)?);
    let (mut kept, mut offset, mut line) = (0, 0u64, Vec::new());
    while kept < lines && reader.read_until(b'\n', &mut line)? != 0 {
        if !line.iter().all(u8::is_ascii_whitespace) {
            kept += 1;
        }
        offset += line.len() as u64;
        line.clear();
    }
    if kept < lines {
        return Err(Error::Unsupported(
            "the journal is shorter than its save".into(),
        ));
    }
    let tail = read_entries(reader, |entry| matches!(entry, Entry::Moved { .. }))?;
    if tail.damaged.is_some() {
        return Err(Error::Unsupported("the journal is damaged".into()));
    }
    let moves = tail.entries;
    for name in ["checkpoint.snap", "checkpoint.json"] {
        match fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            result => result?,
        }
    }
    let modified = fs::metadata(&path)?.modified()?;
    if moves.is_empty() {
        let file = OpenOptions::new().write(true).open(&path)?;
        file.set_len(offset)?;
        file.set_modified(modified)?;
    } else {
        // Publish the saved prefix and its rename chain together, even after a crash.
        use std::io::{Read, copy};
        write_atomic_with(&path, |file| {
            let mut writer = BufWriter::new(file);
            copy(&mut File::open(&path)?.take(offset), &mut writer)?;
            for entry in moves {
                serde_json::to_writer(&mut writer, &entry)?;
                writer.write_all(b"\n")?;
            }
            writer.flush()?;
            writer.get_ref().set_modified(modified)
        })?;
    }
    Ok(())
}

/// Undo records moved out of memory, deflated, kept in one file. The space
/// of records no longer needed is reused, and given back when it is at the
/// end of the file, so the file stays about the size of what it holds.
pub struct SpillFile {
    file: File,
    /// (offset, length) of each record; `None` once discarded.
    index: Vec<Option<(u64, u64)>>,
    /// Unused ranges inside the file: offset to length, never adjacent.
    free: std::collections::BTreeMap<u64, u64>,
    end: u64,
}

impl SpillFile {
    /// Where `len` bytes go: the first free range that fits, else the end.
    fn allocate(&mut self, len: u64) -> u64 {
        let fit = self
            .free
            .iter()
            .find(|&(_, &l)| l >= len)
            .map(|(&at, &l)| (at, l));
        match fit {
            Some((at, l)) => {
                self.free.remove(&at);
                if l > len {
                    self.free.insert(at + len, l - len);
                }
                at
            }
            None => {
                self.end += len;
                self.end - len
            }
        }
    }

    fn release(&mut self, mut at: u64, mut len: u64) {
        if let Some((&before, &l)) = self.free.range(..at).next_back()
            && before + l == at
        {
            self.free.remove(&before);
            at = before;
            len += l;
        }
        if let Some(l) = self.free.remove(&(at + len)) {
            len += l;
        }
        if at + len == self.end {
            self.end = at;
            let _ = self.file.set_len(at);
        } else {
            self.free.insert(at, len);
        }
    }
}

fn pack_spill(bytes: Vec<u8>) -> std::io::Result<Vec<u8>> {
    let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(&bytes)?;
    e.finish()
}

impl sumi_core::SpillStore for SpillFile {
    fn put(&mut self, bytes: Vec<u8>) -> std::io::Result<u64> {
        self.put_packed(pack_spill(bytes)?)
    }

    fn packer(&self) -> Option<fn(Vec<u8>) -> std::io::Result<Vec<u8>>> {
        Some(pack_spill)
    }

    fn put_packed(&mut self, packed: Vec<u8>) -> std::io::Result<u64> {
        use std::io::{Seek, SeekFrom};
        let len = packed.len() as u64;
        let at = self.allocate(len);
        let written = self
            .file
            .seek(SeekFrom::Start(at))
            .and_then(|_| self.file.write_all(&packed));
        if let Err(e) = written {
            self.release(at, len);
            return Err(e);
        }
        self.index.push(Some((at, len)));
        Ok(self.index.len() as u64 - 1)
    }

    fn discard(&mut self, id: u64) {
        if let Some((at, len)) = self.index.get_mut(id as usize).and_then(Option::take) {
            self.release(at, len);
        }
    }

    fn get(&mut self, id: u64) -> std::io::Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let (at, len) = self
            .index
            .get(id as usize)
            .copied()
            .flatten()
            .ok_or_else(|| std::io::Error::other("no such spilled record"))?;
        self.file.seek(SeekFrom::Start(at))?;
        let mut packed = vec![0; len as usize];
        self.file.read_exact(&mut packed)?;
        let mut out = Vec::new();
        flate2::read::DeflateDecoder::new(packed.as_slice()).read_to_end(&mut out)?;
        Ok(out)
    }
}

#[cfg(test)]
mod protection_tests {
    use super::*;

    #[test]
    fn protected_sessions_survive_cleanup_until_unprotected() {
        let root = std::env::temp_dir().join(format!(
            "sumi-protection-{}-{}",
            std::process::id(),
            now_ms()
        ));
        // Old sessions have no marker. The timestamps are deliberately old
        // so the test need not sleep before exercising both retention paths.
        let mcp = mcp_root(&root);
        for (folder, meta) in [
            (&root, r#"{"created":123,"file":"canvas.sai2"}"#),
            (&mcp, r#"{"created":123}"#),
        ] {
            let dir = folder.join("123-1");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("base.snap"), []).unwrap();
            fs::write(dir.join("meta.json"), meta).unwrap();
            // Ended normally: crashed sessions are never cleaned up.
            fs::write(dir.join("closed"), []).unwrap();
            let info = list(folder).pop().unwrap();
            assert!(!info.protected);
            set_protected(&info, true).unwrap();
            set_protected(&info, true).unwrap();
            assert!(list(folder)[0].protected);
        }
        assert_eq!(prune_all(&root, Duration::ZERO, Duration::ZERO), 0);

        let window = list(&root).pop().unwrap();
        let lock = take_lock(&window.dir.join("lock")).unwrap();
        assert!(set_protected(&window, false).is_err());
        drop(lock);
        set_protected(&window, false).unwrap();
        assert!(!list(&root)[0].protected);
        assert_eq!(prune_all(&root, Duration::ZERO, Duration::ZERO), 1);
        assert!(!window.dir.exists());

        // Cleanup of incomplete sessions must also honor protection.
        let server = list(&mcp).pop().unwrap();
        fs::remove_file(server.dir.join("base.snap")).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        assert!(now_ms() > mtime_ms(&server.dir));
        assert_eq!(prune_all(&root, Duration::ZERO, Duration::ZERO), 0);
        assert!(server.dir.is_dir());
        delete(&server).unwrap();
        fs::remove_dir(mcp).unwrap();
        fs::remove_dir(root).unwrap();
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    #[test]
    fn cleanup_rechecks_closed_after_listing() {
        let root = root("reopened");
        let dir = session(&root, &root.join("drawing.sai2"), 0, true);
        let listed = only(&root);
        // Reopening and exiting without edits removes only the closed marker.
        drop(Session::resume(&dir).unwrap());
        assert!(remove_inactive(&dir, || eligible_under_lock(&listed, true)).is_err());
        assert!(dir.join("base.snap").is_file());
        fs::remove_dir_all(root).unwrap();
    }

    fn add_layer() -> Entry {
        Entry::Apply {
            cmd: Command::AddLayer {
                name: None,
                above: None,
                parent: None,
            },
            merge: None,
            author: Default::default(),
            batch: None,
        }
    }

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "sumi-retention-{name}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    /// One edit, a save to `file`, then `after` more edits; closed or left
    /// as a crash.
    fn session(root: &Path, file: &Path, after: usize, close: bool) -> PathBuf {
        let doc = Document::new(32, 32, None).unwrap();
        let mut s = Session::start(root, &doc, None).unwrap();
        s.wait();
        s.record(&add_layer()).unwrap();
        fs::write(file, b"saved").unwrap();
        s.saved(file).unwrap();
        for _ in 0..after {
            s.record(&add_layer()).unwrap();
        }
        let dir = s.dir().to_path_buf();
        if close {
            s.close();
        } else {
            s.wait();
            drop(s);
        }
        dir
    }

    fn only(root: &Path) -> SessionInfo {
        let mut all = list(root);
        assert_eq!(all.len(), 1);
        all.pop().unwrap()
    }

    #[test]
    fn recovery_filters_match_full_journals_in_a_mixed_folder() {
        let root = root("mixed");
        let doc = Document::new(32, 32, None).unwrap();
        let mut live = Session::start(&root, &doc, None).unwrap();
        live.wait();
        live.record(&add_layer()).unwrap();
        let make = |name: &str, tail, closed| session(&root, &root.join(name), tail, closed);
        let stale = make("stale.sai2", 0, false);
        let closed = make("closed.sai2", 0, true);
        let cut = make("cut.sai2", 1, true);
        let lost = make("lost.sai2", 0, true);
        fs::remove_file(lost.join("journal.jsonl")).unwrap();
        let legacy = make("legacy.sai2", 1, true);
        fs::write(legacy.join("meta.json"), br#"{"created":1}"#).unwrap();
        let broken = make("bad.sai2", 0, true);
        let journal = broken.join("journal.jsonl");
        let mut bytes = fs::read(&journal).unwrap();
        bytes.splice(0..0, b"{\"e\":\"apply\"}\n".iter().copied());
        fs::write(journal, bytes).unwrap();
        let protected = make("protected.png", 0, true);
        fs::write(protected.join("protected"), []).unwrap();
        let unlinked = make("gone.png", 0, true);
        std::thread::sleep(Duration::from_millis(20));
        let crash = make("crash.sai2", 0, false);
        let since = mtime_ms(&crash.join("journal.jsonl"));
        let missing = make("missing.sai2", 0, false);
        fs::remove_file(missing.join("journal.jsonl")).unwrap();
        let damaged = make("damaged.sai2", 0, false);
        OpenOptions::new()
            .append(true)
            .open(damaged.join("journal.jsonl"))
            .unwrap()
            .write_all(b"garbage\n")
            .unwrap();
        let empty = make("empty.sai2", 0, false);
        fs::write(empty.join("journal.jsonl"), []).unwrap();
        WHOLE_READS.set(0);
        let all = list(&root);
        assert_eq!(WHOLE_READS.get(), 11);
        let offered = |s: &&SessionInfo| {
            s.crashed && s.updated >= since && (s.entries > 0 || s.damaged.is_some())
        };
        let old: Vec<_> = all.iter().filter(offered).collect();
        assert!(old.iter().any(|s| s.dir == crash));
        assert!(!old.iter().any(|s| s.dir == stale));
        WHOLE_READS.set(0);
        let now = crashed_since(&root, since);
        assert_eq!(WHOLE_READS.get(), 3); // crash, damaged, empty
        assert_eq!(old, now.iter().filter(offered).collect::<Vec<_>>());
        for s in &all {
            assert_eq!(s, &session_info(&root, &s.dir).unwrap());
        }
        let other = root.join("unrelated.sai2");
        fs::write(&other, b"different").unwrap();
        WHOLE_READS.set(0);
        assert!(find_saved_for_reopen(&root, &other).is_none());
        assert_eq!(WHOLE_READS.get(), 0);
        for name in [
            "closed.sai2",
            "cut.sai2",
            "legacy.sai2",
            "bad.sai2",
            "damaged.sai2",
            "lost.sai2",
            "crash.sai2",
        ] {
            let path = root.join(name);
            // Original newest-first search, including the old metadata
            // rule and replay range, independent of the prefilters.
            let old = all.iter().filter(|s| !s.alive).find_map(|s| {
                let j = read_journal(&s.dir).ok()?;
                let i = j
                    .iter()
                    .enumerate()
                    .rfind(|(i, e)| {
                        matches!(e, Entry::Saved {path: p, size: 5, mtime}
                        if *mtime == mtime_ms(&path) && path_after_moves(&j,*i,p) == path)
                    })?
                    .0;
                let meta: Meta =
                    serde_json::from_slice(&fs::read(s.dir.join("meta.json")).unwrap()).unwrap();
                if meta
                    .saved
                    .is_some_and(|save| save.line != i + 1 || save.crc != content(&path).unwrap().1)
                {
                    return None;
                }
                let mode = if j[i + 1..].iter().all(|e| matches!(e, Entry::Moved { .. })) {
                    Replay::Full
                } else {
                    Replay::Upto(i + 1)
                };
                Some((s.clone(), i + 1, mode))
            });
            WHOLE_READS.set(0);
            assert_eq!(old, find_saved_for_reopen(&root, &path), "{name}");
            assert!(WHOLE_READS.get() <= 1);
        }
        // No time boundary other than zero is near. Compare the old
        // full-parse decisions with the files actually kept or shortened.
        std::thread::sleep(Duration::from_millis(20));
        let expected: Vec<_> = all
            .iter()
            .map(|s| {
                let j = read_whole_journal(&s.dir).unwrap();
                let keep = if s.alive || s.crashed || s.protected || j.damaged.is_some() {
                    Some(j.entries.len())
                } else {
                    let link = Link::of(&j.entries);
                    match link.classify(false, true).1 {
                        Protection::All => Some(j.entries.len()),
                        Protection::Part => link.saved_line,
                        Protection::None => None,
                    }
                };
                (&s.dir, keep)
            })
            .collect();
        WHOLE_READS.set(0);
        assert_eq!(prune(&root, retention(30), Duration::ZERO), 4);
        assert_eq!(WHOLE_READS.get(), 4); // cut, lost, legacy, unlinked
        for (dir, keep) in expected {
            assert_eq!(
                dir.exists().then(|| read_journal(dir).unwrap().len()),
                keep,
                "{dir:?}"
            );
        }
        assert!(closed.exists() && broken.exists() && !unlinked.exists());
        assert_eq!(read_journal(&cut).unwrap().len(), 2);
        live.close();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn renamed_files_keep_their_history_linked() {
        let root = root("moved");
        let folder = root.join("art");
        fs::create_dir_all(&folder).unwrap();
        // a running session: its file is renamed, then edited
        let doc = Document::new(32, 32, None).unwrap();
        let a = folder.join("a.sai2");
        let mut s = Session::start(&root, &doc, Some(&a)).unwrap();
        s.wait();
        s.record(&add_layer()).unwrap();
        fs::write(&a, b"saved").unwrap();
        s.saved(&a).unwrap();
        let b = folder.join("b.sai2");
        fs::rename(&a, &b).unwrap();
        s.moved(&a, &b).unwrap();
        let journal = read_journal(s.dir()).unwrap();
        let link = Link::of(&journal);
        assert!(link.saved_line.is_some() && link.at_save && !link.broken);
        // a rename that has nothing to do with it is not recorded
        let entries = s.entries();
        s.moved(&root.join("other.sai2"), &root.join("x.sai2"))
            .unwrap();
        assert_eq!(s.entries(), entries);
        // a later edit is not counted as saved
        s.record(&add_layer()).unwrap();
        assert!(!Link::of(&read_journal(s.dir()).unwrap()).at_save);
        let dir = s.dir().to_path_buf();
        s.close();
        assert_eq!(only(&root).file.as_deref(), Some(b.as_path()));
        assert_eq!(find_saved(&root, &b).map(|(i, _)| i.dir), Some(dir.clone()));
        // an ended session follows its folder being renamed
        let renamed = root.join("works");
        fs::rename(&folder, &renamed).unwrap();
        assert_eq!(moved(&root, &folder, &renamed), 1);
        let c = renamed.join("b.sai2");
        assert_eq!(only(&root).file.as_deref(), Some(c.as_path()));
        assert_eq!(find_saved(&root, &c).map(|(i, _)| i.dir), Some(dir.clone()));
        assert!(find_saved(&root, &b).is_none());
        let (_, protection) = only(&root).link.classify(false, true);
        assert_eq!(protection, Protection::Part);
        // nothing to do for an unrelated rename
        assert_eq!(moved(&root, &root.join("elsewhere"), &root.join("x")), 0);
        replay(&dir, Replay::Full).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn classification_follows_the_sai_recovery_window() {
        let linked = Link {
            saved_line: Some(3),
            at_save: true,
            broken: false,
        };
        let tail = Link {
            at_save: false,
            ..linked
        };
        let moved = Link {
            saved_line: None,
            at_save: true,
            broken: true,
        };
        let never = Link::default();
        use Protection as P;
        use Status as S;
        assert_eq!(linked.classify(false, true), (S::Saved, P::All));
        assert_eq!(tail.classify(false, true), (S::Unsaved, P::Part));
        assert_eq!(moved.classify(false, true), (S::Unlinked, P::None));
        assert_eq!(never.classify(false, true), (S::Unsaved, P::None));
        assert_eq!(tail.classify(true, false), (S::Working, P::Part));
        for link in [linked, tail, moved, never] {
            assert_eq!(link.classify(false, false), (S::Crashed, P::All));
        }
    }

    #[test]
    fn a_partly_locked_session_loses_only_its_unlinked_tail() {
        let root = root("part");
        let file = root.join("canvas.SAI2");
        let dir = session(&root, &file, 2, true);
        let info = only(&root);
        assert_eq!(
            (info.status, info.protection()),
            (Status::Unsaved, Protection::Part)
        );
        assert_eq!((info.entries, info.link.saved_line), (4, Some(2)));
        let age = mtime_ms(&dir.join("journal.jsonl"));
        // "older than zero" needs a millisecond to have passed
        std::thread::sleep(Duration::from_millis(20));
        let hour = Duration::from_secs(3600);
        assert_eq!(prune(&root, hour, hour), 0, "nothing expired yet");
        assert_eq!(prune(&root, hour, Duration::ZERO), 1, "tail cut");
        let info = only(&root);
        assert_eq!(
            (info.status, info.protection()),
            (Status::Saved, Protection::All)
        );
        assert_eq!(info.entries, 2);
        assert_eq!(mtime_ms(&dir.join("journal.jsonl")), age, "age kept");
        assert_eq!(prune(&root, hour, Duration::ZERO), 0, "fully locked now");
        // reopening the file still finds its history
        assert_eq!(find_saved(&root, &file).map(|(_, n)| n), Some(2));
        assert!(replay(&dir, Replay::Full).is_ok());
        // the link is lost when the file changes
        fs::write(&file, b"overwritten elsewhere").unwrap();
        let info = only(&root);
        assert_eq!(
            (info.status, info.protection()),
            (Status::Unlinked, Protection::None)
        );
        assert_eq!(prune(&root, hour, Duration::ZERO), 1, "deletion target");
        assert!(list(&root).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn linked_sessions_follow_the_linked_period_and_others_the_unlinked_one() {
        let root = root("periods");
        session(&root, &root.join("a.sai2"), 0, true);
        std::thread::sleep(Duration::from_millis(20));
        let hour = Duration::from_secs(3600);
        let info = only(&root);
        assert_eq!(
            (info.status, info.protection()),
            (Status::Saved, Protection::All)
        );
        assert_eq!(prune(&root, hour, Duration::ZERO), 0);
        assert_eq!(prune(&root, Duration::ZERO, hour), 1);

        // Saving another format never links the history.
        session(&root, &root.join("a.psd"), 0, true);
        std::thread::sleep(Duration::from_millis(20));
        let info = only(&root);
        assert_eq!(
            (info.status, info.protection()),
            (Status::Saved, Protection::None)
        );
        assert_eq!(prune(&root, Duration::ZERO, hour), 0);
        assert_eq!(prune(&root, hour, Duration::ZERO), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_run_marker_returns_the_previous_start() {
        let root = root("run");
        assert_eq!(swap_run_marker(&root), 0);
        let first = mtime_ms(&root.join("run.dat"));
        std::thread::sleep(Duration::from_millis(20));
        let previous = swap_run_marker(&root);
        assert!(previous > 0 && previous <= first + 1000);
        assert!(swap_run_marker(&root) > previous);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_comparison_preserves_utf16_units() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        assert_eq!(
            strip_base(
                Path::new(r"\\SERVER\Share\Été\file"),
                Path::new(r"\\server\SHARE\ÉTÉ")
            ),
            Some(Path::new("file"))
        );
        assert!(strip_base(Path::new("i\u{307}/file"), Path::new("\u{130}")).is_none());
        assert!(strip_base(Path::new("SS/file"), Path::new("ß")).is_none());
        let a = PathBuf::from(OsString::from_wide(&[0xd800]));
        let b = PathBuf::from(OsString::from_wide(&[0xd801]));
        assert!(strip_base(&a, &b).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn find_saved_matches_different_case() {
        let root = root("find-case");
        let file = root.join("Art.sai2");
        let dir = session(&root, &file, 0, true);
        let typed = root.join("ART.SAI2");
        if typed.is_file() {
            assert_eq!(
                find_saved(&root, &typed).map(|(info, _)| info.dir),
                Some(dir)
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn saved_path_follows_viewer_rename_with_different_case() {
        let saved = r"C:\drawings\art\page.sai2";
        let journal = [
            Entry::Saved {
                path: saved.into(),
                size: 8,
                mtime: 1,
            },
            Entry::Moved {
                from: r"C:\drawings\Art".into(),
                to: r"C:\drawings\Archive".into(),
            },
        ];
        assert_eq!(
            path_after_moves(&journal, 0, saved),
            Path::new(r"C:\drawings\Archive\page.sai2")
        );
    }

    #[test]
    fn crashed_sessions_are_locked_and_never_cleaned_up() {
        let root = root("crash");
        let dir = session(&root, &root.join("b.psd"), 1, false);
        std::thread::sleep(Duration::from_millis(20));
        let info = only(&root);
        assert!(info.crashed);
        assert_eq!(
            (info.status, info.protection()),
            (Status::Crashed, Protection::All)
        );
        assert_eq!(prune(&root, Duration::ZERO, Duration::ZERO), 0);
        assert!(dir.join("journal.jsonl").exists());
        // Standalone MCP crashes have no window to delete them from.
        let mcp = mcp_root(&root);
        let crashed = session(&mcp, &root.join("c.psd"), 1, false);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(prune_all(&root, Duration::ZERO, Duration::ZERO), 1);
        assert!(!crashed.exists() && dir.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_line_keeps_the_commands_before_it() {
        let root = root("damaged");
        let doc = Document::new(32, 32, None).unwrap();
        let mut s = Session::start(&root, &doc, None).unwrap();
        assert!(s.wait().is_none());
        for _ in 0..3 {
            s.record(&add_layer()).unwrap();
        }
        let dir = s.dir().to_path_buf();
        drop(s);
        // A broken line with more after it (a power loss, or a command
        // this build does not know).
        let journal = dir.join("journal.jsonl");
        let line = serde_json::to_string(&add_layer()).unwrap();
        let mut f = OpenOptions::new().append(true).open(&journal).unwrap();
        f.write_all(b"\0\0{\"e\":\n").unwrap();
        f.write_all(format!("{line}\n").as_bytes()).unwrap();
        drop(f);
        let info = only(&root);
        assert!(info.crashed);
        assert_eq!((info.entries, info.damaged), (3, Some(4)));
        let replayed = replay(&dir, Replay::Full).unwrap();
        assert_eq!(replayed.document().walk().len(), doc.walk().len() + 3);
        // It is not continued: the lines after the damage stay as they are.
        let before = fs::read(&journal).unwrap();
        let error = Session::resume_crashed(&dir).err().unwrap();
        assert!(error.to_string().contains("line 4"), "{error}");
        assert_eq!(fs::read(&journal).unwrap(), before);
        // Recovered elsewhere, it stops being a crash but stays listed.
        retire(&dir).unwrap();
        let info = only(&root);
        assert!(!info.crashed && info.closed);
        assert_eq!(info.damaged, Some(4));
        // Automatic cleanup leaves it alone.
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(prune(&root, Duration::ZERO, Duration::ZERO), 0);
        assert_eq!(fs::read(&journal).unwrap(), before);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn fast_recovery_passes_damage_before_the_checkpoint() {
        let root = root("damaged-checkpoint");
        let doc = Document::new(32, 32, None).unwrap();
        let start = doc.walk().len();
        let mut ed = Editor::new(doc.clone());
        let mut s = Session::start(&root, &doc, None).unwrap();
        s.wait();
        let add = |ed: &mut Editor, s: &mut Session| {
            let Entry::Apply { cmd, .. } = add_layer() else {
                unreachable!()
            };
            ed.apply(cmd).unwrap();
            s.record(&add_layer()).unwrap();
        };
        add(&mut ed, &mut s);
        add(&mut ed, &mut s);
        s.checkpoint(ed.document());
        assert!(s.wait().is_none());
        add(&mut ed, &mut s);
        let dir = s.dir().to_path_buf();
        drop(s);
        // Ruin the first line in place.
        let journal = dir.join("journal.jsonl");
        let mut bytes = fs::read(&journal).unwrap();
        let first = bytes.iter().position(|&b| b == b'\n').unwrap();
        bytes[..first].fill(b'x');
        fs::write(&journal, &bytes).unwrap();
        assert_eq!(only(&root).damaged, Some(1));
        let fast = replay(&dir, Replay::Fast).unwrap();
        assert_eq!(fast.document().walk().len(), start + 3);
        let full = replay(&dir, Replay::Full).unwrap();
        assert_eq!(full.document().walk().len(), start);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn spill_file_reuses_and_gives_back_space() {
        use sumi_core::SpillStore;
        let root = root("spill-space");
        let doc = Document::new(8, 8, None).unwrap();
        let mut s = Session::start(&root, &doc, None).unwrap();
        s.wait();
        let mut f = s.spill_file().unwrap();
        // Pseudo-random bytes barely compress, so sizes stay predictable.
        let bytes = |n: usize, seed: u32| {
            let mut x = seed;
            (0..n)
                .map(|_| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    (x >> 16) as u8
                })
                .collect::<Vec<u8>>()
        };
        let a = f.put(bytes(4000, 1)).unwrap();
        let b = f.put(bytes(4000, 2)).unwrap();
        let c = f.put(bytes(4000, 3)).unwrap();
        let end = f.end;
        f.discard(b);
        // A smaller record fits where b was: the file does not grow.
        let d = f.put(bytes(1000, 4)).unwrap();
        assert_eq!(f.end, end);
        assert_eq!(f.get(a).unwrap(), bytes(4000, 1));
        assert_eq!(f.get(c).unwrap(), bytes(4000, 3));
        assert_eq!(f.get(d).unwrap(), bytes(1000, 4));
        assert!(f.get(b).is_err());
        // Freeing everything gives the whole file back.
        for id in [c, a, d] {
            f.discard(id);
        }
        assert_eq!((f.end, f.free.len()), (0, 0));
        assert_eq!(f.file.metadata().unwrap().len(), 0);
        drop(f);
        drop(s);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn junk_at_the_end_is_not_damage() {
        let root = root("junk-tail");
        let doc = Document::new(32, 32, None).unwrap();
        let mut s = Session::start(&root, &doc, None).unwrap();
        s.wait();
        s.record(&add_layer()).unwrap();
        s.record(&add_layer()).unwrap();
        let dir = s.dir().to_path_buf();
        drop(s);
        let mut f = OpenOptions::new()
            .append(true)
            .open(dir.join("journal.jsonl"))
            .unwrap();
        f.write_all(&[0; 64]).unwrap();
        drop(f);
        let info = only(&root);
        assert_eq!((info.entries, info.damaged), (2, None));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn pruning_after_rename_keeps_saved_history() {
        let root = root("review-prune-rename");
        let old = root.join("a.sai2");
        let new = root.join("b.sai2");
        let dir = session(&root, &old, 1, true);
        fs::rename(&old, &new).unwrap();
        assert_eq!(moved(&root, &old, &new), 1);
        assert_eq!(only(&root).protection(), Protection::Part);
        // The retention clock and filesystem timestamp both count milliseconds.
        let updated = only(&root).updated;
        while now_ms() <= updated {
            std::thread::sleep(Duration::from_millis(1));
        }
        let hour = Duration::from_secs(3600);
        assert_eq!(prune(&root, hour, Duration::ZERO), 1);
        let saved_line = find_saved(&root, &new).map(|(_, n)| n);
        let removed = prune(&root, hour, Duration::ZERO);
        let survived = dir.join("base.snap").is_file();
        fs::remove_dir_all(root).unwrap();
        assert_eq!((saved_line, removed, survived), (Some(2), 0, true));
    }

    #[test]
    fn rename_preserves_replay_without_terminal_newline() {
        let root = root("review-rename-newline");
        let old = root.join("a.sai2");
        let new = root.join("b.sai2");
        let dir = session(&root, &old, 1, false);
        let journal = dir.join("journal.jsonl");
        let bytes = fs::read(&journal).unwrap();
        fs::write(&journal, bytes.strip_suffix(b"\n").unwrap()).unwrap();
        assert!(replay(&dir, Replay::Full).is_ok());
        fs::rename(&old, &new).unwrap();
        moved(&root, &old, &new);
        let replayed = replay(&dir, Replay::Full).map(|_| ());
        fs::remove_dir_all(root).unwrap();
        replayed.expect("a viewer rename made a recoverable journal unreadable");
    }

    #[cfg(windows)]
    #[test]
    fn rename_tracks_same_windows_folder_with_different_case() {
        let root = root("review-rename-case");
        let folder = root.join("Art");
        let typed = root.join("ART");
        fs::create_dir(&folder).unwrap();
        if !typed.is_dir() {
            fs::remove_dir_all(root).unwrap();
            return;
        }
        let file = folder.join("a.sai2");
        let dir = session(&root, &file, 0, true);
        let new = root.join("Renamed");
        fs::rename(&typed, &new).unwrap();
        let updated = moved(&root, &typed, &new);
        let found = find_saved(&root, &new.join("a.sai2")).map(|(s, _)| s.dir);
        fs::remove_dir_all(root).unwrap();
        assert_eq!((updated, found), (1, Some(dir)));
    }

    #[test]
    fn viewer_rename_keeps_ended_standalone_session_linked() {
        let root = root("review-standalone-rename");
        let standalone = mcp_root(&root);
        let old = root.join("a.sai2");
        let new = root.join("b.sai2");
        let dir = session(&standalone, &old, 0, true);
        assert_eq!(only(&standalone).protection(), Protection::All);
        fs::rename(&old, &new).unwrap();
        // The viewer passes the common history root after a rename.
        moved(&root, &old, &new);
        let protected = only(&standalone).protection();
        let found = find_saved(&standalone, &new).map(|(s, _)| s.dir);
        fs::remove_dir_all(root).unwrap();
        assert_eq!((protected, found), (Protection::All, Some(dir)));
    }
}

#[cfg(test)]
mod spill_benchmark {
    use super::*;
    use sumi_core::{Color, Layer, Target};

    #[test]
    #[ignore = "measures the release spill path on the local filesystem"]
    fn whole_layer_spill_latency() {
        let doc = Document::new(4000, 3000, None).unwrap();
        let root = std::env::temp_dir();
        let mut session = Session::start(&root, &doc, None).unwrap();
        session.wait();
        let mut filled = Editor::new(doc);
        let layer = filled.document().layers[0].id;
        filled
            .apply(Command::Fill {
                layer,
                target: Target::Pixels,
                color: Color([27, 103, 219]),
                opacity: 1.0,
            })
            .unwrap();
        let mut doc = filled.document().clone();
        for id in [2, 3] {
            let mut other = Layer::new(id, "Background");
            other.tiles = doc.layers[0].tiles.clone();
            doc.layers.push(other);
        }
        let mut editor = Editor::new(doc);
        editor.set_spill(Box::new(session.spill_file().unwrap()), 0);
        editor
            .apply(Command::Clear {
                layer,
                target: Target::Pixels,
            })
            .unwrap();
        // The most recent step stays resident. A metadata-only step makes
        // the full layer eligible, isolating spill time from the pixel edit.
        let bytes = editor.history_memory();
        let start = std::time::Instant::now();
        editor
            .apply(Command::AddLayer {
                name: None,
                above: None,
                parent: None,
            })
            .unwrap();
        let elapsed = start.elapsed();
        editor.wait_for_spill();
        let flushed = start.elapsed();
        assert!(editor.spill_error().is_none());
        assert_eq!(editor.spilled_steps(), 1);
        eprintln!(
            "4000x3000, 3 layers, {bytes} history bytes, triggering apply: {elapsed:?}, through write completion: {flushed:?}"
        );
        drop(editor);
        let dir = session.dir().to_owned();
        session.close();
        fs::remove_dir_all(dir).unwrap();
    }
}
