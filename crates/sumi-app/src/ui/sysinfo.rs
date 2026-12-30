//! Figures for the status bar's 内存使用量 and 磁盘使用量 boxes.
//!
//! SAI does not say what its two memory percentages are; sumi shows the
//! process's working set as a share of the physical memory, and in brackets
//! the whole system's memory load. 磁盘使用量 is the used share of the drive
//! that holds the undo history.

use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    /// 0–100.
    pub process_memory: f32,
    pub system_memory: f32,
    pub disk: f32,
}

/// Re-reads the figures at most once a second.
#[derive(Default)]
pub struct UsageCache {
    last: Option<(Instant, Usage)>,
}

impl UsageCache {
    pub fn get(&mut self, disk_of: &Path) -> Usage {
        if let Some((at, u)) = self.last
            && at.elapsed() < Duration::from_secs(1)
        {
            return u;
        }
        let u = read(disk_of);
        self.last = Some((Instant::now(), u));
        u
    }
}

#[cfg(windows)]
fn read(disk_of: &Path) -> Usage {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut u = Usage::default();
    // SAFETY: plain Win32 queries filling structs we own; sizes are set as
    // the API requires.
    unsafe {
        let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
        ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut ms) != 0 && ms.ullTotalPhys > 0 {
            u.system_memory = ms.dwMemoryLoad as f32;
            let mut pc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pc, cb) != 0 {
                u.process_memory = pc.WorkingSetSize as f32 / ms.ullTotalPhys as f32 * 100.0;
            }
        }
        // the drive root of `disk_of` (or the path itself when it has none)
        let root: &Path = disk_of.ancestors().last().unwrap_or(disk_of);
        let root = if root.as_os_str().is_empty() {
            disk_of
        } else {
            root
        };
        let wide: Vec<u16> = root.as_os_str().encode_wide().chain(Some(0)).collect();
        let (mut free, mut total, mut total_free) = (0u64, 0u64, 0u64);
        if GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, &mut total, &mut total_free) != 0
            && total > 0
        {
            u.disk = (total - total_free) as f32 / total as f32 * 100.0;
        }
    }
    u
}

#[cfg(target_os = "linux")]
fn read(disk_of: &Path) -> Usage {
    let mut u = Usage::default();
    let file = |name: &str| std::fs::read_to_string(name).unwrap_or_default();
    let (memory, own) = (file("/proc/meminfo"), file("/proc/self/status"));
    if let Some(total) = kilobytes(&memory, "MemTotal:").filter(|t| *t > 0.0) {
        let free = kilobytes(&memory, "MemAvailable:").unwrap_or(total);
        u.system_memory = (total - free) / total * 100.0;
        u.process_memory = kilobytes(&own, "VmRSS:").unwrap_or(0.0) / total * 100.0;
    }
    // the folder may not exist yet: ask the nearest one that does
    if let Some(s) = disk_of
        .ancestors()
        .find_map(|p| rustix::fs::statvfs(p).ok())
        && s.f_blocks > 0
    {
        u.disk = (s.f_blocks - s.f_bfree) as f32 / s.f_blocks as f32 * 100.0;
    }
    u
}

/// A line such as `MemTotal:  16304472 kB` of a file in /proc.
#[cfg(target_os = "linux")]
fn kilobytes(text: &str, name: &str) -> Option<f32> {
    let line = text.lines().find_map(|l| l.strip_prefix(name))?;
    line.split_whitespace().next()?.parse().ok()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn read(_disk_of: &Path) -> Usage {
    Usage::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_are_percentages() {
        let u = UsageCache::default().get(&std::env::temp_dir());
        for v in [u.process_memory, u.system_memory, u.disk] {
            assert!((0.0..=100.0).contains(&v), "{u:?}");
        }
        #[cfg(any(windows, target_os = "linux"))]
        assert!(u.system_memory > 0.0 && u.disk > 0.0, "{u:?}");
    }
}
