//! CPU workers used by rendering, resampling and selection, following SAI 2's
//! "CPU 分配方式" (Settings → Environment).
//!
//! There is one worker per physical core (within the process affinity). The
//! setting pins each worker to its core (0), only suggests the core's first
//! processor (1), or leaves placement to Windows (2); only the last uses the
//! core count, which is why the dialog enables that field only there. Workers
//! run below normal priority. Workers are spawned per operation, so a change
//! applies to the next operation.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{cell::Cell, thread};

use serde::{Deserialize, Serialize};

/// SAI's three radios, in its byte order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CpuAssignment {
    /// 系统空闲时将拥有最快的响应速度 (默认): each worker pinned to its core.
    #[default]
    Fastest,
    /// 系统高负载时也不会降低响应速度: each worker prefers its core.
    Responsive,
    /// 委托系统分配处理器: no placement; the core count limits the workers.
    System,
}

impl CpuAssignment {
    fn from_byte(b: u8) -> Self {
        match b {
            1 => Self::Responsive,
            2 => Self::System,
            _ => Self::Fastest,
        }
    }

    fn byte(self) -> u8 {
        match self {
            Self::Fastest => 0,
            Self::Responsive => 1,
            Self::System => 2,
        }
    }
}

/// One physical core inside the process affinity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Core {
    /// Logical processors of this core (0 when the platform gives no masks).
    pub mask: u64,
    /// Lowest logical processor number of the core (SAI's ideal processor).
    pub first: u32,
}

/// What one worker thread does to its own scheduling when it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Affinity(u64),
    Ideal(u32),
    System,
}

// Low two bits hold the assignment. The upper bits can represent far more
// workers than the platform has processors.
static SETTINGS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy)]
pub(crate) struct Config {
    assignment: CpuAssignment,
    cores: usize,
}

pub(crate) fn snapshot() -> Config {
    let bits = SETTINGS.load(Ordering::Relaxed);
    Config {
        assignment: CpuAssignment::from_byte((bits & 3) as u8),
        cores: bits >> 2,
    }
}

/// Physical cores available to the process, detected once.
pub fn topology() -> &'static [Core] {
    static CORES: OnceLock<Vec<Core>> = OnceLock::new();
    CORES.get_or_init(|| {
        let cores = detect();
        if cores.is_empty() {
            let n = std::thread::available_parallelism().map_or(1, |n| n.get());
            (0..n as u32).map(|first| Core { mask: 0, first }).collect()
        } else {
            cores
        }
    })
}

/// Number of worker slots: SAI's physical core count.
pub fn available() -> usize {
    topology().len().max(1)
}

/// Apply the environment settings. `cores` is SAI's "所用 CPU 核心数"
/// (0 = all); it only takes effect with [`CpuAssignment::System`].
pub fn configure(assignment: CpuAssignment, cores: usize) {
    let bits = (cores.min(usize::MAX >> 2) << 2) | usize::from(assignment.byte());
    SETTINGS.store(bits, Ordering::Relaxed);
}

pub fn assignment() -> CpuAssignment {
    snapshot().assignment
}

pub fn limit() -> usize {
    snapshot().cores
}

fn worker_count(assignment: CpuAssignment, cores: usize, available: usize) -> usize {
    let available = available.max(1);
    match (assignment, cores) {
        (CpuAssignment::System, n) if n > 0 => n.min(available),
        _ => available,
    }
}

fn placement(assignment: CpuAssignment, core: Core) -> Placement {
    match assignment {
        CpuAssignment::Fastest if core.mask != 0 => Placement::Affinity(core.mask),
        CpuAssignment::Responsive if core.mask != 0 => Placement::Ideal(core.first),
        _ => Placement::System,
    }
}

/// The worker configuration a setting produces on a given topology.
pub fn plan(assignment: CpuAssignment, cores: usize, topology: &[Core]) -> Vec<Placement> {
    let count = worker_count(assignment, cores, topology.len());
    topology
        .iter()
        .take(count)
        .map(|&core| placement(assignment, core))
        .collect()
}

/// The effective worker count. Individual algorithms may impose lower limits.
pub fn workers() -> usize {
    snapshot().workers()
}

impl Config {
    pub(crate) fn workers(self) -> usize {
        worker_count(self.assignment, self.cores, available())
    }

    /// Assign cores in submission order using the same snapshot that sized the work.
    pub(crate) fn scope<'env, T>(self, run: impl for<'s> FnOnce(&WorkerScope<'s, 'env>) -> T) -> T {
        thread::scope(|scope| {
            run(&WorkerScope {
                scope,
                assignment: self.assignment,
                next: Cell::new(0),
            })
        })
    }
}

pub(crate) struct WorkerScope<'s, 'env> {
    scope: &'s thread::Scope<'s, 'env>,
    assignment: CpuAssignment,
    next: Cell<usize>,
}

impl<'s> WorkerScope<'s, '_> {
    pub(crate) fn spawn<T: Send + 's>(
        &self,
        work: impl FnOnce() -> T + Send + 's,
    ) -> thread::ScopedJoinHandle<'s, T> {
        let index = self.next.get();
        self.next.set(index + 1);
        let mode = self.assignment;
        self.scope.spawn(move || {
            place_worker(index, mode);
            work()
        })
    }
}

/// Called first thing on worker thread `index` of a parallel operation.
pub fn enter_worker(index: usize) {
    place_worker(index, assignment());
}

/// Priority of SAI's background job coordinator and history writer. Only
/// their parallel image workers get a physical-core assignment.
pub fn enter_background() {
    #[cfg(windows)]
    // SAFETY: the pseudo-handle names the calling thread.
    unsafe {
        win::SetThreadPriority(win::GetCurrentThread(), win::THREAD_PRIORITY_BELOW_NORMAL);
    }
}

fn place_worker(index: usize, mode: CpuAssignment) {
    enter_background();
    let place = topology()
        .get(index)
        .map_or(Placement::System, |&core| placement(mode, core));
    #[cfg(windows)]
    {
        // SAFETY: the pseudo-handle names the calling thread; these only change
        // its own priority and processor preference.
        unsafe {
            let thread = win::GetCurrentThread();
            match place {
                Placement::Affinity(mask) => {
                    win::SetThreadAffinityMask(thread, mask as usize);
                }
                Placement::Ideal(first) => {
                    win::SetThreadIdealProcessor(thread, first);
                }
                Placement::System => {}
            }
        }
    }
    #[cfg(not(windows))]
    let _ = place;
}

#[cfg(windows)]
fn detect() -> Vec<Core> {
    use win::*;
    let mut process = 0usize;
    let mut system = 0usize;
    // SAFETY: both outputs are valid; GetCurrentProcess is a pseudo-handle.
    if unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) } == 0
        || process == 0
    {
        return Vec::new();
    }
    let mut len = 0u32;
    // SAFETY: a NULL buffer with length 0 only reports the required length.
    unsafe { GetLogicalProcessorInformation(std::ptr::null_mut(), &mut len) };
    let count = len as usize / size_of::<ProcessorInfo>();
    if count == 0 {
        return Vec::new();
    }
    let mut info: Vec<ProcessorInfo> = (0..count)
        .map(|_| ProcessorInfo {
            mask: 0,
            relationship: 0,
            reserved: [0; 2],
        })
        .collect();
    let mut len = (count * size_of::<ProcessorInfo>()) as u32;
    // SAFETY: the buffer holds exactly `len` bytes of records.
    if unsafe { GetLogicalProcessorInformation(info.as_mut_ptr(), &mut len) } == 0 {
        return Vec::new();
    }
    info.truncate(len as usize / size_of::<ProcessorInfo>());
    cores_from(
        process as u64,
        info.iter()
            .filter(|i| i.relationship == RELATION_PROCESSOR_CORE)
            .map(|i| i.mask as u64),
    )
}

#[cfg(not(windows))]
fn detect() -> Vec<Core> {
    Vec::new()
}

/// Restrict each core's mask to the process affinity, then order the cores
/// by their lowest available processor.
fn cores_from(process: u64, core_masks: impl Iterator<Item = u64>) -> Vec<Core> {
    let mut by_first = [0u64; 64];
    for mask in core_masks {
        let mask = mask & process;
        if mask != 0 {
            let first = mask.trailing_zeros() as usize;
            if by_first[first] == 0 {
                by_first[first] = mask;
            }
        }
    }
    by_first
        .iter()
        .enumerate()
        .filter(|(_, m)| **m != 0)
        .map(|(first, &mask)| Core {
            mask,
            first: first as u32,
        })
        .collect()
}

#[cfg(windows)]
#[allow(non_snake_case)]
mod win {
    use std::ffi::c_void;

    pub const RELATION_PROCESSOR_CORE: u32 = 0;
    pub const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;

    /// SYSTEM_LOGICAL_PROCESSOR_INFORMATION (32 bytes on x64).
    #[repr(C)]
    pub struct ProcessorInfo {
        pub mask: usize,
        pub relationship: u32,
        pub reserved: [u64; 2],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetCurrentProcess() -> *mut c_void;
        pub fn GetCurrentThread() -> *mut c_void;
        pub fn GetProcessAffinityMask(
            process: *mut c_void,
            process_mask: *mut usize,
            system_mask: *mut usize,
        ) -> i32;
        pub fn GetLogicalProcessorInformation(buffer: *mut ProcessorInfo, length: *mut u32) -> i32;
        pub fn SetThreadAffinityMask(thread: *mut c_void, mask: usize) -> usize;
        pub fn SetThreadIdealProcessor(thread: *mut c_void, ideal: u32) -> u32;
        pub fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
        pub fn GetThreadPriority(thread: *mut c_void) -> i32;
    }
}

/// Exercise the same tile worker dispatch used by compositing, observing actual
/// thread ids and thread placement rather than just the stored setting.
/// Restores the previous setting.
pub fn selftest() -> Vec<(&'static str, bool)> {
    use std::collections::HashSet;
    use std::sync::Barrier;

    struct Restore(CpuAssignment, usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            configure(self.0, self.1);
        }
    }
    let previous = snapshot();
    let _restore = Restore(previous.assignment, previous.cores);
    let actual_threads = |count: usize| {
        let keys: Vec<_> = (0..count).map(|i| (i as i32, 0)).collect();
        let ready = Barrier::new(count);
        crate::document::par_tiles(&keys, |_, _| {
            ready.wait();
            std::thread::current().id()
        })
        .into_iter()
        .collect::<HashSet<_>>()
        .len()
    };
    configure(CpuAssignment::System, 1);
    let one = actual_threads(1) == 1 && workers() == 1;
    configure(CpuAssignment::System, 2);
    let expected = available().min(2);
    let multiple = actual_threads(expected) == expected;
    configure(CpuAssignment::System, usize::MAX);
    let bounded = workers() == available();
    configure(CpuAssignment::Fastest, 1);
    let all_cores = workers() == available();
    let placed = placement_applies();
    vec![
        ("CPU core setting uses one rendering worker", one),
        (
            "CPU core setting changes actual rendering workers",
            multiple,
        ),
        (
            "CPU core setting is bounded by available processors",
            bounded,
        ),
        (
            "CPU core setting only limits the system-assigned mode",
            all_cores,
        ),
        ("CPU assignment places worker threads", placed),
    ]
}

/// Observe the actual workers created by the image-algorithm scope.
fn placement_applies() -> bool {
    #[cfg(windows)]
    {
        let observe = |core: Core, mode| {
            // SAFETY: both setters return the previous value on this short-lived
            // thread. MAXIMUM_PROCESSORS (64) queries the ideal processor.
            unsafe {
                let thread = win::GetCurrentThread();
                let priority = win::GetThreadPriority(thread);
                let ideal = win::SetThreadIdealProcessor(thread, 64);
                let mut process = 0;
                let mut system = 0;
                win::GetProcessAffinityMask(win::GetCurrentProcess(), &mut process, &mut system);
                let mask = win::SetThreadAffinityMask(thread, process);
                priority == win::THREAD_PRIORITY_BELOW_NORMAL
                    && match placement(mode, core) {
                        Placement::Affinity(expected) => mask as u64 == expected,
                        Placement::Ideal(expected) => ideal == expected && mask == process,
                        Placement::System => mask == process,
                    }
            }
        };
        [
            CpuAssignment::Fastest,
            CpuAssignment::Responsive,
            CpuAssignment::System,
        ]
        .into_iter()
        .all(|mode| {
            configure(mode, 0);
            snapshot().scope(|workers| {
                let handles: Vec<_> = topology()
                    .iter()
                    .take(2)
                    .map(|&core| workers.spawn(move || observe(core, mode)))
                    .collect();
                handles.into_iter().all(|h| h.join().unwrap_or(false))
            })
        })
    }
    #[cfg(not(windows))]
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Four cores with two logical processors each, the second core outside
    /// the process affinity.
    fn smt() -> Vec<Core> {
        cores_from(
            0b1111_0011,
            [0b11, 0b1100, 0b11_0000, 0b1100_0000].into_iter(),
        )
    }

    #[test]
    fn topology_is_one_entry_per_core_inside_the_affinity() {
        let first = |mask: u64, first| Core { mask, first };
        assert_eq!(
            smt(),
            vec![first(0b11, 0), first(0b11_0000, 4), first(0b1100_0000, 6)]
        );
    }

    #[test]
    fn each_assignment_produces_its_worker_configuration() {
        let cores = smt();
        assert_eq!(
            plan(CpuAssignment::Fastest, 1, &cores),
            vec![
                Placement::Affinity(0b11),
                Placement::Affinity(0b11_0000),
                Placement::Affinity(0b1100_0000)
            ],
            "pinned, one per core, core count ignored"
        );
        assert_eq!(
            plan(CpuAssignment::Responsive, 1, &cores),
            vec![
                Placement::Ideal(0),
                Placement::Ideal(4),
                Placement::Ideal(6)
            ],
            "ideal processor = first processor of each core"
        );
        assert_eq!(
            plan(CpuAssignment::System, 2, &cores),
            vec![Placement::System; 2],
            "no placement, limited to the core count"
        );
        assert_eq!(plan(CpuAssignment::System, 0, &cores).len(), 3);
        assert_eq!(plan(CpuAssignment::System, 99, &cores).len(), 3);
        let maskless = [Core { mask: 0, first: 0 }];
        assert_eq!(
            plan(CpuAssignment::Fastest, 0, &maskless),
            vec![Placement::System]
        );
    }

    #[test]
    fn assignment_serializes_by_name_and_defaults_to_fastest() {
        assert_eq!(CpuAssignment::default(), CpuAssignment::Fastest);
        for a in [
            CpuAssignment::Fastest,
            CpuAssignment::Responsive,
            CpuAssignment::System,
        ] {
            assert_eq!(CpuAssignment::from_byte(a.byte()), a);
            let json = serde_json::to_string(&a).unwrap();
            assert_eq!(serde_json::from_str::<CpuAssignment>(&json).unwrap(), a);
        }
    }

    static SETTINGS_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn switching_assignment_preserves_in_flight_worker_configuration() {
        let _guard = SETTINGS_TEST.lock().unwrap();
        let original = snapshot();
        configure(CpuAssignment::Fastest, 0);
        let in_flight = snapshot();
        let workers = in_flight.workers();
        configure(CpuAssignment::System, 1);
        let next = snapshot();
        configure(original.assignment, original.cores);
        assert_eq!(workers, available());
        assert_eq!(next.workers(), 1);
        in_flight.scope(|scope| assert_eq!(scope.assignment, CpuAssignment::Fastest));
        next.scope(|scope| assert_eq!(scope.assignment, CpuAssignment::System));
    }

    #[test]
    fn settings_change_actual_tile_workers() {
        let _guard = SETTINGS_TEST.lock().unwrap();
        for (name, ok) in super::selftest() {
            assert!(ok, "{name}");
        }
    }
}
