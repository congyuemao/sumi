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
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

/// Whether everything inside `dir` is a file sumi writes into sessions, so
/// deleting the folder cannot take anything else with it.
fn only_session_files(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    rd.flatten().all(|e| {
        e.file_type().is_ok_and(|t| t.is_file())
            && e.file_name()
                .to_str()
                .is_some_and(|n| SESSION_FILES.contains(&n))
    })
}

/// Open the lock file so no other process can (Windows: no sharing).
fn take_lock(path: &Path) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.share_mode(0);
    }
    let file = o.open(path)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn flock(fd: std::ffi::c_int, operation: std::ffi::c_int) -> std::ffi::c_int;
        }
        // SAFETY: the descriptor stays open for this nonblocking LOCK_EX | LOCK_NB.
        if unsafe { flock(file.as_raw_fd(), 2 | 4) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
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

/// A session being recorded.
pub struct Session {
    dir: PathBuf,
    journal: BufWriter<File>,
    _lock: File,
    entries: usize,
    since_checkpoint: usize,
    last_checkpoint: SystemTime,
    writing: Option<Writing>,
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
        };
        write_atomic(
            &dir.join("meta.json"),
            &serde_json::to_vec(&meta).map_err(|e| bad(e.to_string()))?,
        )?;
        let journal = BufWriter::new(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("journal.jsonl"))?,
        );
        // a clone shares the pixels (copy-on-write), so this is cheap
        let snap = doc.clone();
        let base = dir.join("base.snap");
        let writing = Writing::spawn(true, move || {
            let encoded = snapshot::Encoded::new(&snap, None).map_err(encode_error)?;
            write_snapshot(&base, &encoded)
        });
        Ok(Session {
            dir,
            journal,
            _lock: lock,
            entries: 0,
            since_checkpoint: 0,
            last_checkpoint: SystemTime::now(),
            writing: Some(writing),
        })
    }

    /// Continue recording an ended session whose whole journal was just
    /// replayed (after recovering it, or reopening the file it last saved),
    /// so its history stays one piece.
    pub fn resume(dir: &Path) -> Result<Session> {
        Self::resume_inner(dir, false)
    }

    /// Claim a crash for recovery, checking the closed marker under the
    /// same lock that protects subsequent replay and appends.
    pub fn resume_crashed(dir: &Path) -> Result<Session> {
        Self::resume_inner(dir, true)
    }

    fn resume_inner(dir: &Path, crashed_only: bool) -> Result<Session> {
        let lock = take_lock(&dir.join("lock"))
            .map_err(|_| Error::Unsupported("the session is still in use".into()))?;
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
        let entries = log.len();
        let batch_open = log
            .iter()
            .rev()
            .find_map(|e| match e {
                Entry::BeginBatch => Some(true),
                Entry::EndBatch => Some(false),
                _ => None,
            })
            .unwrap_or(false);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&journal_path)?;
        if file.metadata()?.len() != valid_bytes {
            file.set_len(valid_bytes)?;
        }
        finish_journal_line(&mut file)?;
        let mut session = Session {
            dir: dir.to_path_buf(),
            journal: BufWriter::new(file),
            _lock: lock,
            entries,
            since_checkpoint: 0,
            last_checkpoint: SystemTime::now(),
            writing: None,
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

    /// Journal lines written so far.
    pub fn entries(&self) -> usize {
        self.entries
    }

    /// Append one change to the journal (flushed at once, so a crash right
    /// after loses nothing).
    pub fn record(&mut self, e: &Entry) -> Result<()> {
        let line = serde_json::to_string(e).map_err(|e| bad(e.to_string()))?;
        self.journal.write_all(line.as_bytes())?;
        self.journal.write_all(b"\n")?;
        self.journal.flush()?;
        self.entries += 1;
        self.since_checkpoint += 1;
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
    /// either many changes or a few minutes.
    pub fn checkpoint_due(&self) -> bool {
        self.since_checkpoint > 0
            && (self.since_checkpoint >= 200
                || self.last_checkpoint.elapsed().unwrap_or_default() >= Duration::from_secs(180))
            && self.writing.as_ref().is_none_or(|h| h.is_finished())
    }

    /// Write a checkpoint of `doc` (the state after all journal lines so
    /// far) in the background.
    pub fn checkpoint(&mut self, doc: &Document) {
        if self.writing.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        let snap = doc.clone();
        let entries = self.entries;
        let dir = self.dir.clone();
        self.since_checkpoint = 0;
        self.last_checkpoint = SystemTime::now();
        self.writing = Some(Writing::spawn(false, move || {
            let encoded = snapshot::Encoded::new(&snap, Some(entries)).map_err(encode_error)?;
            write_snapshot(&dir.join("checkpoint.snap"), &encoded)
        }));
    }

    /// The error of a finished background write of the base snapshot: the
    /// session then cannot be recovered. A failed checkpoint only makes
    /// recovery slower (it replays from the base), so it is not reported.
    pub fn take_write_error(&mut self) -> Option<std::io::Error> {
        if !self.writing.as_ref().is_some_and(Writing::is_finished) {
            return None;
        }
        let writing = self.writing.take()?;
        let base = writing.base;
        match writing.join() {
            Err(e) if base => Some(e),
            Err(e) => {
                eprintln!("checkpoint not written: {e}");
                None
            }
            Ok(()) => None,
        }
    }

    /// Wait for background writing (tests, shutdown) and return what
    /// [`Self::take_write_error`] would.
    pub fn wait(&mut self) -> Option<std::io::Error> {
        let writing = self.writing.take()?;
        let base = writing.base;
        writing.join().err().filter(|_| base)
    }

    /// The session ended normally (its document was saved, discarded or
    /// replaced). It stays on disk for the retention period.
    pub fn close(mut self) {
        self.wait();
        let _ = self.journal.flush();
        let _ = fs::write(self.dir.join("closed"), b"");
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
#[derive(Clone, Debug)]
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
    /// when it could not be read at all), so only the lines before it can
    /// be recovered. `None` when it was read whole or not read.
    pub damaged: Option<usize>,
}

impl SessionInfo {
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

fn read_whole_journal(dir: &Path) -> Result<Journal> {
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

/// Skip `lines` complete commands without parsing them, then read the rest
/// like [`read_entries`]. `None` when the journal has fewer.
fn read_entries_after(mut reader: impl BufRead, lines: usize) -> Result<Option<Journal>> {
    let (mut seen, mut offset, mut line) = (0, 0u64, Vec::new());
    while seen < lines {
        if reader.read_until(b'\n', &mut line)? == 0 || !line.ends_with(b"\n") {
            return Ok(None);
        }
        if !line.iter().all(u8::is_ascii_whitespace) {
            seen += 1;
        }
        offset += line.len() as u64;
        line.clear();
    }
    let mut rest = read_entries(reader, |_| true)?;
    rest.valid_bytes += offset;
    rest.damaged = rest.damaged.map(|n| n + lines);
    Ok(Some(rest))
}

/// Read up to the first line that cannot be parsed. The commands after it
/// are left out too: they may depend on the lost one.
fn read_entries(mut reader: impl BufRead, keep: impl Fn(&Entry) -> bool) -> Result<Journal> {
    let mut journal = Journal::default();
    let mut line = Vec::new();
    let mut line_number = 0;
    while reader.read_until(b'\n', &mut line)? != 0 {
        line_number += 1;
        if !line.iter().all(u8::is_ascii_whitespace) {
            match serde_json::from_slice(&line) {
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

/// Every session under `root` that has a base snapshot, newest first.
pub fn list(root: &Path) -> Vec<SessionInfo> {
    list_matching(root, false, true)
}

/// Skip active and clean journals before reading their command payloads.
pub fn crashed(root: &Path) -> Vec<SessionInfo> {
    list_matching(root, true, true)
}

/// Count interrupted sessions from their metadata and live locks alone.
pub fn crashed_count(root: &Path) -> usize {
    list_matching(root, true, false).len()
}

fn list_matching(root: &Path, crashed_only: bool, count_entries: bool) -> Vec<SessionInfo> {
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let dir = e.path();
        if !is_session_dir(&dir) || !dir.join("base.snap").exists() {
            continue;
        }
        let meta: Meta = fs::read(dir.join("meta.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // a lock nobody holds can be taken (and is let go at once)
        let alive = take_lock(&dir.join("lock")).is_err();
        let closed = dir.join("closed").exists();
        if crashed_only && (alive || closed) {
            continue;
        }
        let (entries, link, damaged) = if count_entries {
            match read_whole_journal(&dir) {
                Ok(j) => (j.entries.len(), Link::of(&j.entries), j.damaged),
                Err(_) => (0, Link::default(), Some(0)),
            }
        } else {
            (0, Link::default(), None)
        };
        let updated = mtime_ms(&dir.join("journal.jsonl")).max(meta.created);
        out.push(SessionInfo {
            file: meta.file.map(PathBuf::from),
            created: meta.created,
            updated,
            entries,
            alive,
            closed,
            crashed: !alive && !closed,
            protected: is_protected(&dir),
            status: link.classify(alive, closed).0,
            link,
            damaged,
            dir,
        });
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.updated));
    out
}

/// How much of a session to bring back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replay {
    /// From the base snapshot: the whole undo history (slower).
    Full,
    /// From the latest checkpoint when there is one: only the history
    /// after it, unless undo or redo needs the earlier history.
    Fast,
    /// From the base snapshot up to (and with) journal line `n`.
    Upto(usize),
}

/// Rebuild a session's document and history by replaying its journal.
pub fn replay(dir: &Path, how: Replay) -> Result<Editor> {
    replay_with(dir, how, |_| {})
}

/// Configure each replay attempt (e.g. its spill budget) before applying any edits.
pub fn replay_with(
    dir: &Path,
    mut how: Replay,
    mut configure: impl FnMut(&mut Editor),
) -> Result<Editor> {
    'attempt: loop {
        let checkpoint = || {
            let (doc, entries) =
                snapshot::decode_for_replay(&fs::read(dir.join("checkpoint.snap")).ok()?).ok()?;
            let entries = entries.or_else(|| {
                let bytes = fs::read(dir.join("checkpoint.json")).ok()?;
                Some(
                    serde_json::from_slice::<CheckpointInfo>(&bytes)
                        .ok()?
                        .entries,
                )
            })?;
            // Only the lines after the checkpoint are parsed; the ones
            // before it are counted. A long journal costs little, and a
            // damaged line before the checkpoint does not matter.
            let file = File::open(dir.join("journal.jsonl")).ok()?;
            let after = read_entries_after(BufReader::new(file), entries).ok()??;
            Some((doc, entries, after.entries))
        };
        let fast = (how == Replay::Fast).then(checkpoint).flatten();
        let from_checkpoint = fast.is_some();
        let (doc, skip, journal) = match fast {
            Some(fast) => fast,
            None => {
                let mut journal = read_journal(dir)?;
                if let Replay::Upto(n) = how {
                    journal.truncate(n);
                }
                let base = snapshot::decode_for_replay(&fs::read(dir.join("base.snap"))?)?.0;
                (base, 0, journal)
            }
        };
        let mut ed = Editor::new(doc);
        configure(&mut ed);
        // `i` counts journal lines from the first one.
        for (i, e) in (skip..).zip(journal) {
            let retry_full = from_checkpoint && matches!(e, Entry::Undo | Entry::Redo);
            let r = match e {
                Entry::Apply {
                    cmd,
                    merge,
                    author,
                    batch,
                } => match batch {
                    Some(batch) => ed.apply_tagged(cmd, merge, author, batch).map(|_| ()),
                    None => match merge {
                        Some(k) => ed.apply_merging(cmd, k).map(|_| ()),
                        None => ed.apply(cmd).map(|_| ()),
                    },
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
            };
            if let Err(err) = r {
                if retry_full {
                    how = Replay::Full;
                    continue 'attempt;
                }
                return Err(Error::Unsupported(format!(
                    "replaying journal line {} failed: {err}",
                    i + 1
                )));
            }
        }
        // A crash may have interrupted a batch before its final journal marker.
        ed.end_history_batch();
        return Ok(ed);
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
                Some(journal_prefix(f).ok()?.valid_bytes == len)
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
    for s in list(root) {
        if s.alive {
            continue;
        }
        let Ok(j) = read_journal(&s.dir) else {
            continue;
        };
        let hit = j.iter().enumerate().rev().find_map(|(i, e)| match e {
            Entry::Saved {
                path: p,
                size: sz,
                mtime: mt,
            } if *sz == size
                && *mt == mtime
                && strip_base(&path_after_moves(&j, i, p), path)
                    .is_some_and(|rest| rest.as_os_str().is_empty()) =>
            {
                Some(i + 1)
            }
            _ => None,
        });
        if let Some(n) = hit {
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
    for s in list_matching(root, false, false) {
        if s.alive || (s.crashed && keep_crashed) || s.protected {
            continue;
        }
        let age = now.saturating_sub(s.updated);
        if age <= with_file.min(without_file) {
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
    // folders that never got a base snapshot (crashed at once) and are old
    if let Ok(rd) = fs::read_dir(root) {
        for e in rd.flatten() {
            let d = e.path();
            // Checked before take_lock, which would create a lock file.
            if is_session_dir(&d)
                && !d.join("base.snap").exists()
                && now.saturating_sub(mtime_ms(&d)) > without_file
                && remove_inactive(&d, || !is_protected(&d) && !d.join("base.snap").exists())
                    .is_ok()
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
    if !dir.join("base.snap").is_file() {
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
    for name in SESSION_FILES.iter().filter(|&&n| n != "lock") {
        match fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            result => result?,
        }
    }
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

impl sumi_core::SpillStore for SpillFile {
    fn put(&mut self, bytes: Vec<u8>) -> std::io::Result<u64> {
        use std::io::{Seek, SeekFrom};
        let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(&bytes)?;
        let packed = e.finish()?;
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
