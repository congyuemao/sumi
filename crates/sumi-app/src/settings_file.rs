//! Reading and replacing the JSON files sumi keeps for the user: `ui.json`
//! (interface), `tools.json` (tools), `keys.json` (shortcuts).
//!
//! Three rules, shared by all of them so that no file can miss one:
//!
//! 1. **A damaged entry costs only itself.** [`Repair`] drops the entries
//!    that do not decode (a wrong type, an enum value written by a newer
//!    sumi) and keeps the rest. Without it one unknown word made serde
//!    refuse the whole file, and the user lost every setting.
//! 2. **What was not read is never overwritten without a copy.** A file that
//!    could not be opened, or that lost entries in rule 1, is remembered in
//!    [`PARTLY_READ`]. [`replace`] copies such a file to `<name>.broken`
//!    before it writes over it. The list has to outlive the load: a file that
//!    was locked for a moment at start-up (a virus scanner, a sync client) is
//!    perfectly readable by the time the defaults are saved, so looking at
//!    the file again when saving would not reveal the loss.
//! 3. **The old file survives a failed save.** The new content goes to a
//!    temporary file beside the target, reaches the disk, then takes the name.
//!
//! Limits that need a whole-file refusal (too many entries, over 16 MiB) stay
//! with each settings type: those files are not overwritten at all.

use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::Value;

/// Files whose content did not (all) reach the running program, and which
/// are therefore copied before they are replaced. Process-wide because the
/// loaders are plain functions that return only the settings; the key is the
/// path as the caller spells it, the same for loading and saving.
static PARTLY_READ: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn partly_read() -> std::sync::MutexGuard<'static, BTreeSet<PathBuf>> {
    // Only whole insertions and removals happen under the lock, so the set
    // is still valid if a thread panicked while holding it.
    PARTLY_READ.lock().unwrap_or_else(|e| e.into_inner())
}

/// Remember that some of `path` was not taken over: the user is told at
/// start-up, and the next [`replace`] copies the file first.
pub(crate) fn mark_partly_read(path: &Path) {
    partly_read().insert(path.to_path_buf());
}

/// The names of the files with unread content, for the message at start-up.
/// Reading them does not clear the marks: those end with the copy.
pub(crate) fn partly_read_names() -> Vec<String> {
    partly_read()
        .iter()
        .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
        .collect()
}

/// The file's bytes, `None` when there is no such file. Any other failure
/// marks the file as unread. A file another program has open for a moment is
/// tried again for up to about half a second.
pub(crate) fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    const TRIES: u32 = 10;
    let mut tries = 0;
    loop {
        tries += 1;
        match sumi_core::io::read_small_file(path) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) if in_use(&e) && tries < TRIES => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                eprintln!("sumi: cannot read {}: {e}", path.display());
                mark_partly_read(path);
                return Err(e);
            }
        }
    }
}

/// Another program has the file open without sharing it.
fn in_use(e: &io::Error) -> bool {
    // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
    cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))
}

/// JSON text without the byte order mark some editors put in front (serde
/// refuses it, and the settings would look damaged after a harmless edit).
pub(crate) fn json_text(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

/// Where the copy of a damaged settings file goes.
pub(crate) fn broken_path(path: &Path) -> PathBuf {
    let mut backup = path.as_os_str().to_owned();
    backup.push(".broken");
    backup.into()
}

/// Copy `path` to its `.broken` name if part of it was never read. An error
/// means the only copy of the user's settings is still the original, so the
/// caller must not write.
fn keep_copy(path: &Path) -> io::Result<()> {
    if !partly_read().contains(path) {
        return Ok(());
    }
    match std::fs::copy(path, broken_path(path)) {
        Ok(_) => {}
        // Deleted since the start: nothing left to keep.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // Only now: a failed copy has to be tried again by the next save.
    partly_read().remove(path);
    Ok(())
}

/// Replace `path` with `bytes`, keeping the old file until the new one is
/// complete on disk. On any error the old file is untouched and no temporary
/// file is left.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    replace_with(path, |file| file.write_all(bytes))
}

/// [`replace`] with the writing step given by the caller, so a test can fail
/// it half-way (a full disk).
fn replace_with(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> io::Result<()>,
) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    keep_copy(path)?;
    // A name of its own for every save: two sumi processes (a self-contained
    // start, or a hung first instance) must not write into one file.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (tmp, mut file) = loop {
        let mut name = path.as_os_str().to_os_string();
        name.push(format!(
            ".{}.{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let tmp = PathBuf::from(name);
        match std::fs::File::create_new(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    // Without the sync a power cut after the rename can leave the final name
    // on a file whose content never reached the disk.
    let result = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Drops the parts of a JSON settings object that do not decode, so that the
/// rest does. `dropped` says whether anything was lost.
pub(crate) struct Repair {
    /// The file's name for the log, `None` to stay quiet (a second pass over
    /// the same bytes).
    pub(crate) log: Option<&'static str>,
    pub(crate) dropped: bool,
}

impl Repair {
    pub(crate) fn new(log: Option<&'static str>) -> Self {
        Self {
            log,
            dropped: false,
        }
    }

    pub(crate) fn note(&mut self, place: std::fmt::Arguments<'_>, why: &dyn std::fmt::Display) {
        self.dropped = true;
        if let Some(file) = self.log {
            eprintln!("{file} {place}: {why}");
        }
    }

    /// Remove the entries of the list `field` that are not a `T`. Returns
    /// their original indices, for fields that refer to entries by index.
    pub(crate) fn list<T: DeserializeOwned>(
        &mut self,
        object: &mut Value,
        field: &str,
    ) -> Vec<usize> {
        let mut removed = Vec::new();
        if let Some(items) = object.get_mut(field).and_then(Value::as_array_mut) {
            let mut index = 0;
            items.retain(|item| {
                let ok = match T::deserialize(item) {
                    Ok(_) => true,
                    Err(error) => {
                        self.note(format_args!("{field}[{index}]"), &error);
                        removed.push(index);
                        false
                    }
                };
                index += 1;
                ok
            });
        }
        removed
    }

    /// Replace the entries of `field` that are not a `T` with `fallback`,
    /// for lists whose entries are known by their position.
    pub(crate) fn slots<T: DeserializeOwned>(
        &mut self,
        object: &mut Value,
        field: &str,
        fallback: &Value,
    ) -> Vec<usize> {
        let mut removed = Vec::new();
        if let Some(items) = object.get_mut(field).and_then(Value::as_array_mut) {
            for (i, item) in items.iter_mut().enumerate() {
                if let Err(error) = T::deserialize(&*item) {
                    self.note(format_args!("{field}[{i}]"), &error);
                    item.clone_from(fallback);
                    removed.push(i);
                }
            }
        }
        removed
    }

    /// Remove the fields that a `T` cannot take, each judged on its own; `T`
    /// must fill missing fields (`#[serde(default)]`). Run it after the lists
    /// were repaired, or one bad entry takes its whole list along.
    pub(crate) fn fields<T: DeserializeOwned>(&mut self, object: &mut Value) {
        let Some(fields) = object.as_object_mut() else {
            return;
        };
        fields.retain(|name, value| {
            // `value` is lent to the probe and put back: cloning every
            // palette of a large file would double its memory.
            let mut probe = serde_json::Map::new();
            probe.insert(name.clone(), std::mem::take(value));
            let probe = Value::Object(probe);
            let result = T::deserialize(&probe).map(drop);
            if let Value::Object(mut probe) = probe
                && let Some(original) = probe.remove(name)
            {
                *value = original;
            }
            match result {
                Ok(()) => true,
                Err(error) => {
                    self.note(format_args!("{name}"), &error);
                    false
                }
            }
        });
    }
}

/// Adjust an index into a list that lost the entries `removed` (sorted
/// original indices): the same entry, or 0 when the entry itself is gone.
/// `base` is the index of the list's first entry (1 when 0 means "none").
pub(crate) fn remap_index(value: &mut Value, removed: &[usize], base: usize) {
    if let Some(index) = value.as_u64().and_then(|n| usize::try_from(n).ok())
        && let Some(old) = index.checked_sub(base)
    {
        let next = match removed.binary_search(&old) {
            Ok(_) => 0,
            Err(before) => index - before,
        };
        *value = next.into();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fresh directory, removed at the end of the test.
    pub(crate) struct TempDir(pub(crate) PathBuf);

    impl TempDir {
        pub(crate) fn new(name: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "sumi-{name}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub(crate) fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_interrupted_save_keeps_the_old_file_and_leaves_nothing() {
        let dir = TempDir::new("settings-interrupted");
        let path = dir.0.join("a.json");
        std::fs::write(&path, b"old").unwrap();
        let err = replace_with(&path, |file| {
            file.write_all(b"ne")?;
            Err(io::Error::from(io::ErrorKind::StorageFull))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(dir.names(), ["a.json"]);
        replace(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(dir.names(), ["a.json"]);
    }

    /// The final rename fails while another program holds the target.
    #[cfg(windows)]
    #[test]
    fn a_locked_target_survives_the_save() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new("settings-locked");
        let path = dir.0.join("a.json");
        std::fs::write(&path, b"old").unwrap();
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(replace(&path, b"new").is_err());
        drop(lock);
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(dir.names(), ["a.json"]);
    }

    #[test]
    fn unread_content_is_copied_once_before_it_is_replaced() {
        let dir = TempDir::new("settings-unread");
        let path = dir.0.join("a.json");
        std::fs::write(&path, b"original").unwrap();
        mark_partly_read(&path);
        replace(&path, b"first").unwrap();
        replace(&path, b"second").unwrap();
        assert_eq!(std::fs::read(broken_path(&path)).unwrap(), b"original");
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
    }

    /// If the copy cannot be made (here its name is a folder) the original
    /// is the only one left, so the save has to fail.
    #[test]
    fn no_copy_no_overwrite() {
        let dir = TempDir::new("settings-no-copy");
        let path = dir.0.join("a.json");
        std::fs::write(&path, b"original").unwrap();
        std::fs::create_dir(broken_path(&path)).unwrap();
        mark_partly_read(&path);
        for _ in 0..2 {
            assert!(replace(&path, b"new").is_err());
            assert_eq!(std::fs::read(&path).unwrap(), b"original");
        }
        std::fs::remove_dir(broken_path(&path)).unwrap();
        replace(&path, b"new").unwrap();
        assert_eq!(std::fs::read(broken_path(&path)).unwrap(), b"original");
    }

    #[test]
    fn indices_follow_their_entries() {
        for (index, base, expected) in [(0, 0, 0), (1, 0, 0), (3, 0, 2), (0, 1, 0), (2, 1, 0)] {
            let mut value = Value::from(index);
            remap_index(&mut value, &[1], base);
            assert_eq!(value, expected, "{index} from {base}");
        }
    }
}
