//! Crash logs for bug reports (roadmap A5).
//!
//! When sumi.exe or sumi-mcp.exe panics, [`install`]'s hook writes
//! `crash-<UTC time>.txt` to the log folder (`%LOCALAPPDATA%\sumi\logs`,
//! `SUMI_LOG_DIR` overrides it, the window self-test uses `<SUMI_SELFTEST>\logs`)
//! and leaves an `unreported` note naming it, which the window reads on the
//! next start ([`take_unreported`]) to tell the user where the log is.
//!
//! Nothing is sent anywhere. The log holds the program and version, the
//! system (OS and CPU architecture only), the time, the thread, the panic
//! message and location, and a backtrace — with the user's profile folder,
//! user name and computer name replaced ([`scrub`]): file paths in a
//! message would otherwise name the user. Only the newest [`KEEP`] logs are
//! kept.

use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many crash logs are kept (older ones are deleted when writing).
pub const KEEP: usize = 20;
const UNREPORTED: &str = "unreported";

/// The folder crash logs go to.
pub fn log_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("SUMI_LOG_DIR") {
        return PathBuf::from(d);
    }
    if let Some(d) = std::env::var_os("SUMI_SELFTEST") {
        return PathBuf::from(d).join("logs");
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir)
        .join("sumi")
        .join("logs")
}

/// Write a crash log whenever a thread panics (then run the default hook,
/// which prints the message). `program` is "sumi" or "sumi-mcp".
pub fn install(program: &'static str) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".to_owned());
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        let thread = std::thread::current();
        let report = Report {
            program,
            thread: thread.name().unwrap_or("(unnamed)"),
            message: &message,
            location: &location,
            backtrace: &std::backtrace::Backtrace::force_capture().to_string(),
        };
        let _ = match write(&log_dir(), &report, SystemTime::now()) {
            Ok(path) => writeln!(
                io::stderr(),
                "{program}: crash log written to {}",
                path.display()
            ),
            Err(e) => writeln!(
                io::stderr(),
                "{program}: could not write the crash log: {e}"
            ),
        };
        default(info);
    }));
}

/// What a crash log says.
pub struct Report<'a> {
    pub program: &'a str,
    pub thread: &'a str,
    pub message: &'a str,
    pub location: &'a str,
    pub backtrace: &'a str,
}

impl Report<'_> {
    /// The log text (before [`scrub`]).
    pub fn text(&self, time: SystemTime) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{} {} crash log",
            self.program,
            env!("CARGO_PKG_VERSION")
        );
        let _ = writeln!(out, "time (UTC): {}", utc(time, ' ', ':'));
        let _ = writeln!(
            out,
            "system: {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let _ = writeln!(out, "thread: {}", self.thread);
        let _ = writeln!(out, "location: {}", self.location);
        let _ = writeln!(out, "\nmessage:\n{}\n", self.message);
        let _ = writeln!(out, "backtrace:\n{}", self.backtrace);
        out
    }
}

/// Write `report` to `dir` (created when missing), note it as unreported
/// and delete all but the newest [`KEEP`] logs. Returns the log's path.
pub fn write(dir: &Path, report: &Report, time: SystemTime) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stem = format!("crash-{}", utc(time, '_', '-'));
    // Pruning can leave gaps. Keep collision numbers increasing so that
    // their numeric order still represents generation order next time.
    let prefix = format!("{stem}-");
    let last = std::fs::read_dir(dir).ok().and_then(|entries| {
        entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name();
                collision_number(name.to_str()?.strip_prefix(&prefix)?.strip_suffix(".txt")?)
            })
            .max()
    });
    let mut n = last.and_then(|n| n.checked_add(1)).unwrap_or(1);
    let (path, mut file) = loop {
        let path = if n == 1 {
            dir.join(format!("{stem}.txt"))
        } else {
            dir.join(format!("{stem}-{n}.txt"))
        };
        match std::fs::File::create_new(&path) {
            Ok(file) => break (path, file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                n = n.checked_add(1).unwrap_or(1)
            }
            Err(err) => return Err(err),
        }
    };
    file.write_all(scrub(&report.text(time)).as_bytes())?;
    drop(file);
    if let Some(name) = path.file_name() {
        std::fs::write(dir.join(UNREPORTED), name.to_string_lossy().as_bytes())?;
    }
    prune(dir, &path);
    Ok(path)
}

/// The crash log written since the last call, if any (the note is removed).
pub fn take_unreported(dir: &Path) -> Option<PathBuf> {
    let note = dir.join(UNREPORTED);
    let name = std::fs::read_to_string(&note).ok()?;
    let _ = std::fs::remove_file(&note);
    let path = dir.join(name.trim());
    path.is_file().then_some(path)
}

fn collision_number(s: &str) -> Option<u64> {
    if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|&n| n >= 2)
}

/// Only accept dates and optional collision numbers in the writer's format.
fn log_order(name: &str) -> Option<([u64; 6], u64)> {
    let stem = name.strip_prefix("crash-")?.strip_suffix(".txt")?;
    let (date, time) = stem.split_once('_')?;
    let two = |s: &str| -> Option<u64> {
        if s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()) {
            s.parse().ok()
        } else {
            None
        }
    };
    let mut date = date.split('-');
    let y = date.next()?;
    if y.starts_with('0') || !y.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: u64 = y.parse().ok()?;
    let month = two(date.next()?)?;
    let day = two(date.next()?)?;
    let mut time = time.split('-');
    let hour = two(time.next()?)?;
    let min = two(time.next()?)?;
    let sec = two(time.next()?)?;
    let days = match month {
        2 => {
            28 + u64::from(
                year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)),
            )
        }
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    if date.next().is_some()
        || year < 1970
        || !(1..=days).contains(&day)
        || hour >= 24
        || min >= 60
        || sec >= 60
    {
        return None;
    }
    let suffix = if let Some(s) = time.next() {
        collision_number(s)?
    } else {
        1
    };
    time.next()
        .is_none()
        .then_some(([year, month, day, hour, min, sec], suffix))
}

fn prune(dir: &Path, current: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut logs: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path == current || !e.file_type().ok()?.is_file() {
                return None;
            }
            Some((log_order(e.file_name().to_str()?)?, path))
        })
        .collect();
    logs.sort_unstable_by_key(|(order, _)| *order);
    let extra = logs.len().saturating_sub(KEEP - 1);
    for (_, old) in &logs[..extra] {
        let _ = std::fs::remove_file(old);
    }
}

/// Replace what would identify the user: the profile folder (in any
/// spelling of its case and slashes), then the user and computer names.
pub fn scrub(text: &str) -> String {
    let mut out = text.to_owned();
    for (var, tag) in [
        ("USERPROFILE", "%USERPROFILE%"),
        ("HOME", "%USERPROFILE%"),
        ("USERNAME", "<user>"),
        ("USER", "<user>"),
        ("COMPUTERNAME", "<computer>"),
    ] {
        if let Some(value) = std::env::var_os(var).and_then(|v| v.into_string().ok()) {
            // a very short name would replace parts of ordinary words
            if value.chars().count() >= 3 {
                out = replace_path(&out, &value, tag);
                if matches!(var, "USERPROFILE" | "HOME") {
                    if let Some(short) = short_path(&value) {
                        if short != value {
                            out = replace_path(&out, &short, tag);
                        }
                    } else if let Some((parent, leaf)) = value.rsplit_once(['/', '\\'])
                        && leaf.len() > 8
                        && leaf.bytes().all(|b| b.is_ascii_alphanumeric())
                    {
                        // An unavailable profile can still appear in a saved path.
                        // Match its conventional DOS stem only under its own parent.
                        let prefix = format!("{parent}/{}~", &leaf[..6]);
                        out = replace_spelling(&out, &prefix, tag, true);
                    }
                }
            }
        }
    }
    out
}

#[cfg(windows)]
fn short_path(path: &str) -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetShortPathNameW(long: *const u16, short: *mut u16, size: u32) -> u32;
    }
    let input: Vec<u16> = path.encode_utf16().chain([0]).collect();
    // SAFETY: input is NUL-terminated; a null output with size zero queries capacity.
    let size = unsafe { GetShortPathNameW(input.as_ptr(), std::ptr::null_mut(), 0) };
    if size == 0 {
        return None;
    }
    let mut output = vec![0; size as usize];
    // SAFETY: output holds exactly size writable UTF-16 code units.
    let len = unsafe { GetShortPathNameW(input.as_ptr(), output.as_mut_ptr(), size) };
    if len == 0 || len >= size {
        return None;
    }
    String::from_utf16(&output[..len as usize]).ok()
}

#[cfg(not(windows))]
fn short_path(_: &str) -> Option<String> {
    None
}

/// Replace `find` case-insensitively, treating `\` and `/` alike.
fn replace_path(text: &str, find: &str, with: &str) -> String {
    replace_spelling(text, find, with, false)
}

fn replace_spelling(text: &str, find: &str, with: &str, dos_suffix: bool) -> String {
    let norm = |c: char| {
        if c == '\\' {
            '/'
        } else {
            let mut lower = c.to_lowercase();
            let first = lower.next().unwrap_or(c);
            if lower.next().is_none() { first } else { c }
        }
    };
    let key: Vec<char> = find.chars().map(norm).collect();
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let end = i + key.len();
        if end <= chars.len() && chars[i..end].iter().zip(&key).all(|(a, b)| norm(*a) == *b) {
            let digits = if dos_suffix {
                chars[end..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .count()
            } else {
                0
            };
            if !dos_suffix
                || (digits > 0
                    && chars
                        .get(end + digits)
                        .is_none_or(|c| matches!(c, '/' | '\\') || c.is_whitespace()))
            {
                out.push_str(with);
                i = end + digits;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `time` as UTC `YYYY-MM-DD<sep>HH<colon>MM<colon>SS`.
fn utc(time: SystemTime, sep: char, colon: char) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // days since 1970-01-01 to a civil date (Howard Hinnant's algorithm)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}{sep}{:02}{colon}{:02}{colon}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn utc_dates() {
        let at = |s| UNIX_EPOCH + Duration::from_secs(s);
        assert_eq!(utc(at(0), ' ', ':'), "1970-01-01 00:00:00");
        assert_eq!(utc(at(951_782_400), ' ', ':'), "2000-02-29 00:00:00");
        assert_eq!(utc(at(1_795_652_096), '_', '-'), "2026-11-26_00-14-56");
    }

    #[test]
    fn only_generated_calendar_dates_and_suffixes_count_as_logs() {
        let valid = "crash-2000-02-29_23-59-59";
        assert!(log_order(&format!("{valid}-10.txt")).is_some());
        for tail in ["-1.txt", "-02.txt", "-+2.txt", "-2-extra.txt", ".TXT"] {
            assert!(log_order(&format!("{valid}{tail}")).is_none());
        }
        for date in ["1900-02-29", "2026-02-29", "2026-04-31", "2026-00-01"] {
            assert!(log_order(&format!("crash-{date}_00-00-00.txt")).is_none());
        }
    }

    #[cfg(windows)]
    #[test]
    fn scrub_uses_system_profile_spelling() {
        const CHILD: &str = "SUMI_TEST_SHORT_PATH";
        if let Ok(profile) = std::env::var(CHILD) {
            let short = short_path(&profile).expect("existing profile");
            assert_eq!(
                scrub(&format!("{short}/drawing.bmp")),
                "%USERPROFILE%/drawing.bmp"
            );
            return;
        }
        let dir = std::env::temp_dir().join(format!("profile with spaces-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "crashlog::tests::scrub_uses_system_profile_spelling",
            ])
            .env(CHILD, &dir)
            .env("USERPROFILE", &dir)
            .env("HOME", &dir)
            .env("USERNAME", "test identity")
            .env("USER", "test identity")
            .status()
            .unwrap();
        std::fs::remove_dir(dir).unwrap();
        assert!(status.success());
    }

    #[test]
    fn paths_are_replaced_whatever_their_case_and_slashes() {
        let text = r"failed to open C:\Users\Someone\Pictures\a.sai2 and c:/users/someone/b";
        assert_eq!(
            replace_path(text, r"C:\Users\Someone", "%USERPROFILE%"),
            r"failed to open %USERPROFILE%\Pictures\a.sai2 and %USERPROFILE%/b"
        );
    }

    #[test]
    fn crash_logs_are_written_scrubbed_noted_and_pruned() {
        let dir = std::env::temp_dir().join(format!("sumi-crashlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        let message = format!("cannot read {profile}{}x.sai2", std::path::MAIN_SEPARATOR);
        let report = Report {
            program: "sumi",
            thread: "main",
            message: &message,
            location: "src/app.rs:1:1",
            backtrace: "0: main",
        };
        let t0 = UNIX_EPOCH + Duration::from_secs(1_795_652_096);
        let first = write(&dir, &report, t0).unwrap();
        let text = std::fs::read_to_string(&first).unwrap();
        assert!(text.starts_with(&format!("sumi {} crash log", env!("CARGO_PKG_VERSION"))));
        assert!(text.contains("time (UTC): 2026-11-26 00:14:56"));
        assert!(text.contains("x.sai2") && text.contains("src/app.rs:1:1"));
        if profile.chars().count() >= 3 {
            assert!(!text.contains(&profile), "{text}");
            assert!(text.contains("%USERPROFILE%"));
        }
        // a second crash in the same second gets its own file
        let second = write(&dir, &report, t0).unwrap();
        assert_ne!(first, second);
        assert_eq!(take_unreported(&dir), Some(second));
        assert_eq!(take_unreported(&dir), None);
        for i in 1..=KEEP as u64 + 5 {
            write(&dir, &report, t0 + Duration::from_secs(i)).unwrap();
        }
        let left = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("crash-")
            })
            .count();
        assert_eq!(left, KEEP);
        assert!(!first.exists(), "the oldest logs are deleted");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
