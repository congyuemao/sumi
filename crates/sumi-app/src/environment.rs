//! Environment settings that have an effect in sumi's current architecture.
//!
//! On Windows, the priority choices map to the same process priority classes
//! as in SAI 2 (2024). The CPU assignment setting (CPU 分配方式) applies
//! affinity and ideal-processor policies to tile workers in
//! `sumi_core::parallelism` (`par_tiles`). Other workers use only the count.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::i18n::{tr, trf};
use crate::ui::config::{ProcessPriority, UiConfig};

#[cfg(windows)]
fn priority_class(priority: ProcessPriority) -> u32 {
    use windows_sys::Win32::System::Threading::{
        ABOVE_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    };
    match priority {
        ProcessPriority::Normal => NORMAL_PRIORITY_CLASS,
        ProcessPriority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
        ProcessPriority::High => HIGH_PRIORITY_CLASS,
    }
}

pub fn apply_priority(priority: ProcessPriority) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass};
        // SAFETY: GetCurrentProcess returns a valid pseudo-handle; only the
        // explicitly selected non-realtime priority class is requested.
        if unsafe { SetPriorityClass(GetCurrentProcess(), priority_class(priority)) } == 0 {
            return Err(trf(
                "无法更改程序优先级：{error}",
                &[("error", &std::io::Error::last_os_error())],
            ));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        if priority == ProcessPriority::Normal {
            Ok(())
        } else {
            Err(tr("当前系统不支持更改程序优先级").into())
        }
    }
}

pub fn selected_history_root(config: &UiConfig, fallback: &Path) -> PathBuf {
    if std::env::var_os("SUMI_HISTORY_DIR").is_some() {
        fallback.to_path_buf()
    } else {
        config
            .history_directory
            .as_deref()
            .map_or_else(|| fallback.to_path_buf(), |c| history_root_in(c, fallback))
    }
}

/// Where records go when the user chose `chosen`: a `sumi-history` folder
/// inside it, never the folder itself. Cleanup deletes old folders in the
/// history root, and the chosen folder may hold the user's own work.
pub fn history_root_in(chosen: &Path, fallback: &Path) -> PathBuf {
    if chosen == fallback || chosen.file_name().is_some_and(|n| n == "sumi-history") {
        chosen.to_path_buf()
    } else {
        chosen.join("sumi-history")
    }
}

/// Apply a pending move before any sessions open. Configuration is committed
/// before old records are removed. A failed/interrupted copy is repeatable;
/// different existing destination files are never overwritten.
pub fn prepare_history_root(
    config: &mut UiConfig,
    config_path: &Path,
    fallback: &Path,
) -> Result<PathBuf, String> {
    let old = selected_history_root(config, fallback);
    if std::env::var_os("SUMI_HISTORY_DIR").is_some() {
        return Ok(old);
    }
    let Some(next) = config.pending_history_directory.clone() else {
        return Ok(old);
    };
    let copied = copy_history(&old, &history_root_in(&next, fallback))?;
    let previous = config.history_directory.clone();
    config.history_directory = Some(next.clone());
    config.pending_history_directory = None;
    if let Err(err) = config.save(config_path) {
        config.history_directory = previous;
        config.pending_history_directory = Some(next);
        return Err(trf(
            "存储位置尚未更改，无法保存设置：{error}",
            &[("error", &crate::i18n::error_text(&err))],
        ));
    }
    // Each source directory is exclusively locked until removal completes.
    // FILE_SHARE_DELETE permits cleanup without releasing the guard and opening
    // a race with a second sumi process. A failure leaves a safe old copy.
    let mut cleanup_error = None;
    for session in copied {
        if let Err(error) = fs::remove_dir_all(&session.source) {
            cleanup_error = Some(error);
        }
    }
    if let Some(error) = cleanup_error {
        return Err(trf(
            "已切换到新的存储位置；部分旧副本无法清理：{error}",
            &[("error", &crate::i18n::error_text(&error))],
        ));
    }
    Ok(history_root_in(&next, fallback))
}

struct CopiedSession {
    source: PathBuf,
    _lock: File,
}

/// Validate a user's folder choice without writing or moving any history.
pub fn validate_history_directory(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.parent().is_none() {
        return Err(tr("请选择本地磁盘上的文件夹，不能使用磁盘根目录").into());
    }
    if path
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(tr("存储路径不能包含上级目录符号（..）").into());
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err(tr("恢复记录只支持本地磁盘路径").into());
        }
    }
    if path.exists() && !path.is_dir() {
        return Err(tr("选择的存储位置不是文件夹").into());
    }
    Ok(())
}

fn fail(err: impl std::fmt::Display) -> String {
    trf("历史记录存储位置尚未更改：{error}", &[("error", &err)])
}

fn temporary_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{}-{time}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    )
}

fn session_name(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let mut count = 0;
    for part in name.split('-') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        count += 1;
    }
    matches!(count, 2 | 3)
}

fn copy_history(old: &Path, next: &Path) -> Result<Vec<CopiedSession>, String> {
    validate_history_directory(next)?;
    let from = old
        .exists()
        .then(|| fs::canonicalize(old).map_err(fail))
        .transpose()?;
    // Resolve an existing ancestor before creating the proposed directory, so
    // rejecting an overlap does not create a folder inside the old history.
    let mut ancestor = next;
    let mut suffix = Vec::new();
    while !ancestor.exists() {
        suffix.push(
            ancestor
                .file_name()
                .ok_or_else(|| fail(tr("无法解析存储路径")))?,
        );
        ancestor = ancestor
            .parent()
            .ok_or_else(|| fail(tr("无法解析存储路径")))?;
    }
    let mut candidate = fs::canonicalize(ancestor).map_err(fail)?;
    for name in suffix.into_iter().rev() {
        candidate.push(name);
    }
    if let Some(from) = &from {
        if candidate == *from {
            return Ok(Vec::new());
        }
        if candidate.starts_with(from) || from.starts_with(&candidate) {
            return Err(tr("新的存储位置不能包含原位置，也不能位于原位置内").into());
        }
    }
    fs::create_dir_all(next).map_err(fail)?;
    let to = fs::canonicalize(next).map_err(fail)?;
    // Probe writability even when there is no existing history to copy.
    let probe = to.join(format!(".sumi-write-check-{}", temporary_suffix()));
    let mut probe_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(fail)?;
    let probe_result = probe_file
        .write_all(b"sumi history\n")
        .and_then(|_| probe_file.sync_all());
    drop(probe_file);
    let _ = fs::remove_file(&probe);
    probe_result.map_err(fail)?;
    let Some(from) = from else {
        return Ok(Vec::new());
    };
    if sumi_format::history::list(&to)
        .iter()
        .any(|session| session.alive)
    {
        return Err(fail(tr(
            "目标存储位置仍有画布正在使用，请关闭其他 sumi 窗口后重试",
        )));
    }
    let mut copied = Vec::new();
    // First acquire every session lock, before producing any new copy.
    for entry in fs::read_dir(&from).map_err(fail)? {
        let entry = entry.map_err(fail)?;
        if !session_name(&entry.file_name()) {
            continue;
        }
        let source = entry.path();
        if entry.file_type().map_err(fail)?.is_symlink() {
            return Err(fail(tr("存储位置包含链接，未移动任何数据")));
        }
        if !source.is_dir()
            || !source.join("meta.json").is_file()
            || !source.join("journal.jsonl").is_file()
        {
            // Only sumi session folders belong to this setting. Never remove
            // unrelated files that the user may keep beside their history.
            continue;
        }
        let mut options = OpenOptions::new();
        options.write(true).create(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE;
            // Existing Session uses share_mode(0). This fails while another
            // sumi instance owns it, but lets our own cleanup delete the lock.
            options.share_mode(FILE_SHARE_DELETE);
        }
        let lock = options
            .open(source.join("lock"))
            .map_err(|_| fail(tr("仍有画布正在使用历史记录，请关闭其他 sumi 窗口后重试")))?;
        copied.push(CopiedSession {
            source,
            _lock: lock,
        });
    }
    for session in &copied {
        let target = to.join(session.source.file_name().expect("session folder name"));
        copy_tree(&session.source, &target)?;
    }
    Ok(copied)
}

fn same_file(left: &Path, right: &Path) -> std::io::Result<bool> {
    if fs::metadata(left)?.len() != fs::metadata(right)?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (File::open(left)?, File::open(right)?);
    let (mut ba, mut bb) = ([0u8; 65536], [0u8; 65536]);
    loop {
        let na = a.read(&mut ba)?;
        let nb = b.read(&mut bb)?;
        if na != nb || ba[..na] != bb[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

fn copy_tree(source: &Path, target: &Path) -> Result<(), String> {
    if target
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(fail(tr("目标位置包含链接")));
    }
    fs::create_dir_all(target).map_err(fail)?;
    for entry in fs::read_dir(source).map_err(fail)? {
        let entry = entry.map_err(fail)?;
        let name = entry.file_name();
        if name == "lock" {
            continue;
        }
        let destination = target.join(name);
        let kind = entry.file_type().map_err(fail)?;
        if kind.is_symlink()
            || destination
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_symlink())
        {
            return Err(fail(tr("历史记录包含链接")));
        }
        if kind.is_dir() {
            copy_tree(&entry.path(), &destination)?;
        } else if kind.is_file() {
            if destination.exists() {
                if !same_file(&entry.path(), &destination).map_err(fail)? {
                    return Err(fail(trf(
                        "目标中已有不同内容：{path}",
                        &[("path", &destination.display())],
                    )));
                }
            } else {
                // A temporary copy prevents a crash from leaving a truncated
                // destination that could be mistaken for a complete record.
                let temporary =
                    destination.with_extension(format!("sumi-moving-{}", temporary_suffix()));
                let mut input = File::open(entry.path()).map_err(fail)?;
                let mut output = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temporary)
                    .map_err(fail)?;
                let result = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
                drop(output);
                if let Err(error) = result {
                    let _ = fs::remove_file(&temporary);
                    return Err(fail(error));
                }
                fs::rename(&temporary, &destination).map_err(fail)?;
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
mod system_menu {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const SUBCLASS_ID: usize = 0x5355_454e;
    static OPENED: AtomicUsize = AtomicUsize::new(0);

    pub(super) fn handle(frame: &eframe::Frame) -> Option<HWND> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match frame.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(window) => Some(window.hwnd.get() as _),
            _ => None,
        }
    }

    pub(super) fn install(hwnd: HWND, enabled: bool) -> bool {
        // SAFETY: called on the GUI thread with its live window handle. Calling
        // again updates only this subclass's ref-data, preserving the pen hook.
        unsafe { SetWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID, usize::from(enabled)) != 0 }
    }

    unsafe extern "system" fn subclass(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        enabled: usize,
    ) -> LRESULT {
        if msg == WM_SYSCOMMAND && wparam & 0xfff0 == SC_KEYMENU as usize && lparam == 32 {
            if enabled != 0 {
                // SAFETY: the menu belongs to this live window. TrackPopupMenu
                // runs the normal native menu loop; selected commands go back
                // through winit so minimize/restore/close bookkeeping is kept.
                unsafe {
                    let menu = GetSystemMenu(hwnd, 0);
                    let mut rect: RECT = std::mem::zeroed();
                    if !menu.is_null() && GetWindowRect(hwnd, &mut rect) != 0 {
                        let maximized = IsZoomed(hwnd) != 0;
                        let resizable =
                            GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME != 0;
                        for (command, enabled) in [
                            (SC_RESTORE, maximized),
                            (SC_MOVE, !maximized),
                            (SC_SIZE, !maximized && resizable),
                            (SC_MINIMIZE, true),
                            (SC_MAXIMIZE, !maximized && resizable),
                            (SC_CLOSE, true),
                        ] {
                            EnableMenuItem(
                                menu,
                                command,
                                MF_BYCOMMAND | if enabled { MF_ENABLED } else { MF_GRAYED },
                            );
                        }
                        SetMenuDefaultItem(menu, SC_CLOSE, 0);
                        OPENED.fetch_add(1, Ordering::Relaxed);
                        let command = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_LEFTALIGN,
                            rect.left + 8,
                            rect.top + 28,
                            0,
                            hwnd,
                            std::ptr::null(),
                        );
                        if command != 0 {
                            PostMessageW(hwnd, WM_SYSCOMMAND, command as usize, 0);
                        }
                    }
                }
            }
            return 0;
        }
        // SAFETY: unrelated messages must continue through the subclass chain.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    pub(super) fn selftest(hwnd: HWND, restore: bool) -> Vec<(&'static str, bool)> {
        let before = OPENED.load(Ordering::Relaxed);
        install(hwnd, false);
        // SAFETY: same native command emitted by Alt+Space, on our GUI thread.
        unsafe {
            SendMessageW(hwnd, WM_SYSCOMMAND, SC_KEYMENU as usize, 32);
        }
        let disabled = OPENED.load(Ordering::Relaxed) == before;
        install(hwnd, true);
        let raw = hwnd as usize;
        let cancel = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            // SAFETY: the window stays alive throughout this synchronous test.
            unsafe {
                PostMessageW(raw as HWND, WM_CANCELMODE, 0, 0);
            }
        });
        // SAFETY: the helper cancels this native menu without selecting an item.
        unsafe {
            SendMessageW(hwnd, WM_SYSCOMMAND, SC_KEYMENU as usize, 32);
        }
        let _ = cancel.join();
        let enabled = OPENED.load(Ordering::Relaxed) == before + 1;
        install(hwnd, restore);
        vec![
            ("Alt+Space disabled suppresses native menu", disabled),
            ("Alt+Space enabled opens native menu", enabled),
        ]
    }
}

/// Call each GUI frame; the same subclass id updates its flag without stacking.
pub fn install_system_menu(frame: &eframe::Frame, enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    if let Some(hwnd) = system_menu::handle(frame) {
        return if system_menu::install(hwnd, enabled) {
            Ok(())
        } else {
            Err(trf(
                "无法设置系统菜单：{error}",
                &[("error", &std::io::Error::last_os_error())],
            ))
        };
    }
    let _ = (frame, enabled);
    Ok(())
}

pub fn selftest_system_menu(frame: &eframe::Frame, restore: bool) -> Vec<(&'static str, bool)> {
    #[cfg(windows)]
    if let Some(hwnd) = system_menu::handle(frame) {
        return system_menu::selftest(hwnd, restore);
    }
    let _ = (frame, restore);
    Vec::new()
}

/// No real settings paths are touched. Caller supplies its self-test folder.
pub fn selftest(root: &Path) -> Vec<(&'static str, bool)> {
    let mut checks = sumi_core::parallelism::selftest();
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetPriorityClass};
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                let _ = apply_priority(ProcessPriority::Normal);
            }
        }
        let _reset = Reset;
        for (name, priority) in [
            ("normal process priority applies", ProcessPriority::Normal),
            (
                "above-normal process priority applies",
                ProcessPriority::AboveNormal,
            ),
            ("high process priority applies", ProcessPriority::High),
        ] {
            let set = apply_priority(priority).is_ok();
            // SAFETY: read-only query on the current process's pseudo-handle.
            let observed = unsafe { GetPriorityClass(GetCurrentProcess()) };
            checks.push((name, set && observed == priority_class(priority)));
        }
    }
    let migration = (|| -> Result<(), String> {
        let dir = root.join(format!(
            "environment-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(fail)?
                .as_nanos()
        ));
        let (old, next) = (dir.join("old"), dir.join("new"));
        let doc = sumi_core::Document::new(32, 24, Some(sumi_core::Color::WHITE)).map_err(fail)?;
        let mut session = sumi_format::history::Session::start(&old, &doc, None).map_err(fail)?;
        session.wait();
        #[cfg(windows)]
        if copy_history(&old, &next).is_ok() {
            return Err("active session should prevent migration".into());
        }
        session.close();
        let copied = copy_history(&old, &next)?;
        if copied.len() != 1 {
            return Err("session was not copied".into());
        }
        let records = sumi_format::history::list(&next);
        if records.len() != 1 {
            return Err("copied session cannot be listed".into());
        }
        let replayed =
            sumi_format::history::replay(&records[0].dir, sumi_format::history::Replay::Full)
                .map_err(fail)?;
        if replayed.document().width != 32 || replayed.document().height != 24 {
            return Err("copied recovery snapshot changed".into());
        }
        drop(copied);
        // A real config commit switches roots and removes only the copied
        // sessions. SUMI_HISTORY_DIR deliberately overrides that integration.
        if std::env::var_os("SUMI_HISTORY_DIR").is_none() {
            let mut config = UiConfig {
                history_directory: Some(old.clone()),
                pending_history_directory: Some(next.clone()),
                ..UiConfig::default()
            };
            let saved = dir.join("ui.json");
            let active = prepare_history_root(&mut config, &saved, &old)?;
            if active != next.join("sumi-history")
                || config.pending_history_directory.is_some()
                || UiConfig::load(&saved).history_directory != Some(next.clone())
                || !sumi_format::history::list(&old).is_empty()
            {
                return Err("history location commit was not complete".into());
            }
        }
        if copy_history(&next, &next.join("nested")).is_ok() {
            return Err("nested destination must be refused".into());
        }
        Ok(())
    })();
    checks.push((
        "history location migrates replayable records and persists destination",
        migration.is_ok(),
    ));
    if let Err(error) = migration {
        eprintln!("history migration self-test: {error}");
    }
    checks
}

/// `path` relative to `base` when it is `base` or inside it. On Windows
/// the names match whatever the case of their letters, as the file system
/// does (`art\作品` typed in the location bar is the listed `Art\作品`).
pub(crate) fn strip_base(
    path: &std::path::Path,
    base: &std::path::Path,
) -> Option<std::path::PathBuf> {
    sumi_format::history::strip_base(path, base).map(std::path::Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    #[test]
    fn migration_ignores_non_session_names_even_with_history_files() {
        use super::*;
        let root = std::env::temp_dir().join(format!(
            "sumi-migration-names-{}-{}",
            std::process::id(),
            temporary_suffix()
        ));
        let old = root.join("old");
        let next = root.join("next");
        let names = [
            "photos",
            "123",
            "1-",
            "-2",
            "1-2-3-4",
            "1-2-backup",
            "１２-34",
            "1-2",
            "1-2-3",
        ];
        for name in names {
            let path = old.join(name);
            fs::create_dir_all(&path).unwrap();
            for file in ["meta.json", "journal.jsonl", "lock", "keep.txt"] {
                fs::write(path.join(file), b"keep").unwrap();
            }
        }
        let copied = copy_history(&old, &next).unwrap();
        assert_eq!(copied.len(), 2);
        assert!(
            copied
                .iter()
                .all(|s| session_name(s.source.file_name().unwrap()))
        );
        for name in names {
            assert_eq!(next.join(name).exists(), matches!(name, "1-2" | "1-2-3"));
            assert_eq!(fs::read(old.join(name).join("keep.txt")).unwrap(), b"keep");
        }
        drop(copied);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn environment_effects() {
        let root =
            std::env::temp_dir().join(format!("sumi-environment-tests-{}", std::process::id()));
        for (name, ok) in super::selftest(&root) {
            assert!(ok, "{name}");
        }
    }
}
