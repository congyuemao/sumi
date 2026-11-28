//! Directory listing, folder-first sorting and extension filtering adapted from
//! GrazySAI (MIT, 0dece6f), crates/paint-app/src/file_viewer.rs.

use crate::i18n::tr;
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

pub(super) use crate::ui::config::ViewerSort as Sort;

#[cfg(windows)]
#[path = "filesystem/shell.rs"]
mod shell;

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

fn hidden(item: &fs::DirEntry, metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM,
        };
        let _ = item;
        metadata.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = metadata;
        item.file_name().as_encoded_bytes().starts_with(b".")
    }
}

fn entries(dir: &Path) -> io::Result<impl Iterator<Item = (fs::DirEntry, fs::Metadata)>> {
    Ok(fs::read_dir(dir)?.filter_map(|item| {
        let item = item.ok()?;
        let mut metadata = item.metadata().ok()?;
        if hidden(&item, &metadata) {
            return None;
        }
        if metadata.is_symlink() {
            metadata = fs::metadata(item.path()).ok()?;
        }
        Some((item, metadata))
    }))
}

pub(super) fn list(dir: &Path, extensions: &[&str], sort: Sort) -> io::Result<Vec<Entry>> {
    let mut items = Vec::new();
    for (item, metadata) in entries(dir)? {
        let path = item.path();
        let is_dir = metadata.is_dir();
        if !is_dir && !metadata.is_file() {
            continue;
        }
        if !is_dir && !extensions.is_empty() {
            let extension = path.extension().and_then(OsStr::to_str).unwrap_or_default();
            if !extensions
                .iter()
                .any(|ext| extension.eq_ignore_ascii_case(ext))
            {
                continue;
            }
        }
        items.push(Entry {
            name: item.file_name().to_string_lossy().into_owned(),
            path,
            is_dir,
            size: metadata.len(),
            modified: metadata.modified().ok(),
        });
    }
    sort_entries(&mut items, sort);
    Ok(items)
}

fn sort_entries(items: &mut [Entry], sort: Sort) {
    items.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| {
                if matches!(sort, Sort::Extension | Sort::ExtensionModified) && !a.is_dir {
                    let extension = |p: &Path| {
                        p.extension()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_lowercase()
                    };
                    extension(&a.path).cmp(&extension(&b.path))
                } else {
                    Ordering::Equal
                }
            })
            .then_with(|| {
                if matches!(sort, Sort::Modified | Sort::ExtensionModified) {
                    b.modified.cmp(&a.modified)
                } else {
                    Ordering::Equal
                }
            })
            .then_with(|| name_order(&a.name, &b.name))
            .then_with(|| a.path.cmp(&b.path))
    });
}

fn name_order(a: &str, b: &str) -> Ordering {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::StrCmpLogicalW;
        let a: Vec<_> = a.encode_utf16().chain([0]).collect();
        let b: Vec<_> = b.encode_utf16().chain([0]).collect();
        // SAFETY: both null-terminated strings live until the comparison returns.
        unsafe { StrCmpLogicalW(a.as_ptr(), b.as_ptr()) }.cmp(&0)
    }
    #[cfg(not(windows))]
    {
        a.to_lowercase().cmp(&b.to_lowercase())
    }
}

pub(super) fn subdirs(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut directories: Vec<_> = entries(dir)?
        .filter(|(_, metadata)| metadata.is_dir())
        .map(|(item, _)| item.path())
        .collect();
    directories.sort_by(|a, b| {
        let a = a.file_name().unwrap_or_default().to_string_lossy();
        let b = b.file_name().unwrap_or_default().to_string_lossy();
        name_order(&a, &b)
    });
    Ok(directories)
}

pub(super) fn roots(current: &Path) -> Vec<PathBuf> {
    #[cfg(windows)]
    let mut roots = {
        use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
        // SAFETY: queries the system drive-letter bitmap without pointer arguments.
        let drives = unsafe { GetLogicalDrives() };
        (b'A'..=b'Z')
            .filter(|letter| drives & (1 << (letter - b'A')) != 0)
            .map(|letter| PathBuf::from(format!("{}:\\", char::from(letter))))
            .collect::<Vec<_>>()
    };
    #[cfg(not(windows))]
    let mut roots = vec![PathBuf::from("/")];
    if let Some(root) = current.ancestors().last()
        && root.is_absolute()
        && !roots.iter().any(|r| r == root)
    {
        roots.push(root.to_owned());
    }
    roots
}

pub(super) fn display_path(path: &Path, filesystem: bool) -> String {
    // the shell parser rejects forward slashes (`C:/b`): rebuild the path
    // from its components, which joins them with backslashes on Windows
    #[cfg(windows)]
    if !filesystem
        && let Ok(name) = shell::display_path(&path.components().collect::<std::path::PathBuf>())
    {
        return name;
    }
    #[cfg(not(windows))]
    let _ = filesystem;
    path.display().to_string()
}

pub(super) fn format_modified(value: Option<SystemTime>) -> String {
    let Some(time) = value else {
        return "—".into();
    };
    let seconds = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
        Err(error) => {
            let duration = error.duration();
            let seconds = i64::try_from(duration.as_secs()).unwrap_or(i64::MAX);
            (-seconds).saturating_sub(i64::from(duration.subsec_nanos() != 0))
        }
    };
    #[cfg(windows)]
    if let Some(date) = shell::local_date(seconds) {
        return date;
    }
    // Gregorian civil date in UTC (the same March-based calendar as recovery.rs).
    let days = seconds.div_euclid(86400) + 719468;
    let era = days.div_euclid(146097);
    let day_of_era = days.rem_euclid(146097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = (march_month + 2) % 12 + 1;
    let year = era * 400 + year_of_era + i64::from(month <= 2);
    let minutes = seconds.rem_euclid(86400) / 60;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        minutes / 60,
        minutes % 60,
        seconds.rem_euclid(60)
    )
}

pub(super) fn child_path(parent: &Path, name: &str) -> io::Result<PathBuf> {
    // Always accept a single ordinary filename. Win32 aliases and trailing dots or
    // spaces could redirect a request to a different object than the confirmation.
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let numbered_device = device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    if !matches!(
        Path::new(name).components().next(),
        Some(Component::Normal(_))
    ) || name.ends_with(['.', ' '])
        || name.chars().any(|c| c < ' ' || r#"<>:"/\|?*"#.contains(c))
        || matches!(
            device.as_str(),
            "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
        )
        || numbered_device
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr("请输入有效的单个文件名或文件夹名"),
        ));
    }
    Ok(parent.join(name))
}

pub(super) fn create_folder(parent: &Path, name: &str) -> io::Result<PathBuf> {
    let path = child_path(parent, name)?;
    fs::create_dir(&path)?;
    Ok(path)
}

pub(super) fn rename(path: &Path, name: &str) -> io::Result<PathBuf> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let target = child_path(parent, name)?;
    if path != target {
        rename_exclusive(path, &target)?;
    }
    Ok(target)
}

#[cfg(windows)]
fn rename_exclusive(source: &Path, target: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let source = shell::wide(source)?;
    let target = shell::wide(target)?;
    // SAFETY: both paths are valid terminated UTF-16 buffers. MoveFileW refuses
    // to replace a destination, even if it appeared after confirmation.
    if unsafe { MoveFileW(source.as_ptr(), target.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_exclusive(source: &Path, target: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_char, c_int, c_uint};
    use std::os::unix::ffi::OsStrExt;
    let source = CString::new(source.as_os_str().as_bytes())?;
    let target = CString::new(target.as_os_str().as_bytes())?;
    #[cfg(target_os = "linux")]
    let result = {
        unsafe extern "C" {
            fn renameat2(
                old_fd: c_int,
                old: *const c_char,
                new_fd: c_int,
                new: *const c_char,
                flags: c_uint,
            ) -> c_int;
        }
        // SAFETY: the paths are terminated strings; AT_FDCWD and RENAME_NOREPLACE
        // request an atomic, non-replacing rename.
        unsafe { renameat2(-100, source.as_ptr(), -100, target.as_ptr(), 1) }
    };
    #[cfg(target_os = "macos")]
    let result = {
        unsafe extern "C" {
            fn renamex_np(old: *const c_char, new: *const c_char, flags: c_uint) -> c_int;
        }
        // SAFETY: both terminated paths live through the RENAME_EXCL call.
        unsafe { renamex_np(source.as_ptr(), target.as_ptr(), 4) }
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn rename_exclusive(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(super) fn recycle(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    #[cfg(windows)]
    {
        shell::recycle(path)
    }
    #[cfg(target_os = "linux")]
    {
        // gio trash returns an error for files on a volume without a trash folder.
        if std::process::Command::new("gio")
            .args(["trash", "--"])
            .arg(path)
            .status()?
            .success()
        {
            Ok(())
        } else {
            Err(io::Error::other(tr("无法将项目移到回收站")))
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn paths_under_a_renamed_folder_match_whatever_their_case() {
        let base = Path::new(r"C:\Pictures\Art");
        assert_eq!(
            crate::environment::strip_base(Path::new(r"C:\Pictures\Art\作品\a.sai2"), base),
            Some(PathBuf::from(r"作品\a.sai2"))
        );
        assert_eq!(
            crate::environment::strip_base(base, base),
            Some(PathBuf::new())
        );
        let typed = crate::environment::strip_base(Path::new(r"c:\pictures\art\作品"), base);
        if cfg!(windows) {
            assert_eq!(typed, Some(PathBuf::from("作品")));
        } else {
            assert_eq!(typed, None);
        }
        // a sibling whose name only starts the same is not inside
        assert_eq!(
            crate::environment::strip_base(Path::new(r"C:\Pictures\Artwork"), base),
            None
        );
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .unwrap();
            let base = workspace.join("target/codex/test-env/file-viewer");
            fs::create_dir_all(&base).unwrap();
            let dir = base.join(format!(
                "{tag}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn list_filters_extensions_and_keeps_directories() {
        let dir = TestDir::new("listing");
        let sub = create_folder(&dir.0, "文件夹").unwrap(); // i18n: keep
        fs::write(dir.0.join("z.txt"), b"hello").unwrap();
        fs::write(dir.0.join("A.PNG"), [1, 2, 3]).unwrap();
        let rows = list(&dir.0, &["png"], Sort::Name).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].path, sub);
        assert!(rows[0].is_dir);
        assert_eq!(rows[1].name, "A.PNG");
        assert_eq!(rows[1].size, 3);
        assert_eq!(subdirs(&dir.0).unwrap(), vec![sub]);
        assert_eq!(list(&dir.0, &[], Sort::Name).unwrap().len(), 3);
        assert!(list(&dir.0.join("missing"), &[], Sort::Name).is_err());
        assert!(roots(&dir.0).iter().any(|root| dir.0.starts_with(root)));
    }

    #[test]
    fn four_sort_modes_use_timestamp_and_name_tiebreakers() {
        let mut rows =
            [("c.png", 9), ("a.psd", 10), ("B.PNG", 7), ("d.png", 9)].map(|(name, time)| Entry {
                name: name.into(),
                path: name.into(),
                size: 0,
                is_dir: false,
                modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(time)),
            });
        for (sort, expected) in [
            (Sort::Name, ["a.psd", "B.PNG", "c.png", "d.png"]),
            (Sort::Extension, ["B.PNG", "c.png", "d.png", "a.psd"]),
            (Sort::Modified, ["a.psd", "c.png", "d.png", "B.PNG"]),
            (
                Sort::ExtensionModified,
                ["c.png", "d.png", "B.PNG", "a.psd"],
            ),
        ] {
            sort_entries(&mut rows, sort);
            assert_eq!(
                rows.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
                expected
            );
        }
        assert_eq!(format_modified(None), "—");
        assert!(
            format_modified(Some(
                SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
            ))
            .starts_with("2023-11-")
        );
    }

    #[test]
    fn namespace_and_filesystem_paths_refer_to_the_same_directory() {
        let dir = TestDir::new("path");
        let path = create_folder(&dir.0, "测试子目录").unwrap(); // i18n: keep
        assert_eq!(display_path(&path, true), path.display().to_string());
        #[cfg(windows)]
        {
            let name = display_path(&path, false);
            assert!(name.ends_with("测试子目录")); // i18n: keep
            assert!(name.contains(" / "), "{name}");
            assert_ne!(name, display_path(&path, true));
        }
        #[cfg(not(windows))]
        assert_eq!(display_path(&path, false), display_path(&path, true));
    }

    #[test]
    fn operations_accept_only_single_names_and_preserve_existing_data() {
        let dir = TestDir::new("operations");
        let folder = create_folder(&dir.0, "子目录").unwrap(); // i18n: keep
        for invalid in [
            "",
            ".",
            "..",
            "../escape",
            "a/b",
            r"a\b",
            "D:other",
            "CON.txt",
            "NUL",
            "a.",
            "x ",
            "evil:stream",
        ] {
            assert!(child_path(&dir.0, invalid).is_err(), "{invalid}");
        }
        let target = dir.0.join("occupied.txt");
        fs::write(&target, b"keep").unwrap();
        let source = dir.0.join("source.txt");
        fs::write(&source, b"original").unwrap();
        assert!(rename(&source, "occupied.txt").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert_eq!(fs::read(&source).unwrap(), b"original");
        assert!(create_folder(&dir.0, "occupied.txt").is_err());
        let renamed = rename(&source, "result.txt").unwrap();
        assert_eq!(fs::read(renamed).unwrap(), b"original");
        assert!(rename(&folder, "新目录").unwrap().is_dir()); // i18n: keep
        assert!(recycle(Path::new("relative.txt")).is_err());
    }
}
