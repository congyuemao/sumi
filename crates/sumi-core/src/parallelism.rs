//! CPU workers for rendering, resampling and selection. See the
//! "CPU 分配方式" setting under Settings → Environment.
//!
//! There is one worker per physical core (within the process affinity). The
//! setting pins each worker to its core (0), only suggests the core's first
//! processor (1), or leaves placement to Windows (2); only the last uses the
//! core count, which is why the dialog enables that field only there. Workers
//! run below normal priority. Workers are spawned per operation, so a change
//! applies to the next operation.
//!
//! # Below normal, but not when somebody waits
//!
//! Low priority keeps sumi out of the way of other programs, and of its own
//! window thread. It has a trap: Windows gives a processor to a lower priority
//! thread only when no higher one wants it. While another program keeps every
//! core busy at normal priority (a video export, a compiler), a low priority
//! worker may not run for minutes, and the window thread that waits for it
//! stands still just as long, although *it* has normal priority.
//!
//! So whoever waits for such a thread does it through this module:
//! `Worker::join` and the end of `Config::scope` for image workers,
//! [`Background::hurry`] for the undo writer. Short waits change nothing; a
//! wait longer than `PATIENCE_MS` raises the threads to normal priority,
//! where they get their fair share.
//!
//! Only a thread that has normal priority itself does this. A filter preview
//! computes in a low priority thread with workers of its own; raising those
//! would set them against the workers that redraw the canvas while the slider
//! is still being dragged, which is what the low priority is there to prevent.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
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
            let workers = WorkerScope {
                scope,
                assignment: self.assignment,
                next: Cell::new(0),
                crew: Arc::default(),
                crowded: urgent() && uptime_ms() < CROWDED_UNTIL.load(Ordering::Relaxed),
            };
            let result = run(&workers);
            // `thread::scope` now waits for workers nobody joined.
            workers.crew.wait_for_all();
            result
        })
    }
}

pub(crate) struct WorkerScope<'s, 'env> {
    scope: &'s thread::Scope<'s, 'env>,
    assignment: CpuAssignment,
    next: Cell<usize>,
    crew: Arc<Crew>,
    /// The machine was crowded a moment ago and an urgent thread waits: start
    /// the workers at normal priority.
    crowded: bool,
}

impl<'s> WorkerScope<'s, '_> {
    pub(crate) fn spawn<T: Send + 's>(
        &self,
        work: impl FnOnce() -> T + Send + 's,
    ) -> Worker<'s, T> {
        let index = self.next.get();
        self.next.set(index + 1);
        let (mode, crowded) = (self.assignment, self.crowded);
        let itself = Background::default();
        self.crew.add(itself.clone());
        let thread = itself.clone();
        let handle = self.scope.spawn(move || {
            place_worker(index, mode, &thread, !crowded);
            work()
        });
        Worker {
            handle,
            itself,
            crew: Arc::clone(&self.crew),
        }
    }
}

/// A running image worker.
pub(crate) struct Worker<'s, T> {
    handle: thread::ScopedJoinHandle<'s, T>,
    itself: Background,
    crew: Arc<Crew>,
}

impl<T> Worker<'_, T> {
    /// Wait for the worker's result, hurrying all workers of the operation if
    /// it takes long: they often share one list of tiles, and the others are
    /// waited for next anyway.
    pub(crate) fn join(self) -> thread::Result<T> {
        self.crew.wait_for(&self.itself);
        self.handle.join()
    }
}

/// How long to wait for a low priority thread before raising it. Longer than
/// a worker that does get the processor needs to start and finish a small
/// job, shorter than what a hand on the pen would notice.
#[cfg(windows)]
const PATIENCE_MS: u32 = 12;

/// How long image workers keep normal priority after some had to be raised.
/// Then the lower one is tried again, since the other program may be done.
#[cfg(windows)]
const CROWDED_MS: u64 = 1000;

/// Whether the calling thread has normal priority or more, so that somebody
/// may be waiting for what it does.
#[cfg(windows)]
fn urgent() -> bool {
    // SAFETY: the pseudo-handle names the calling thread.
    unsafe { win::GetThreadPriority(win::GetCurrentThread()) >= 0 }
}

#[cfg(not(windows))]
fn urgent() -> bool {
    false
}

/// The end of that time, on the [`uptime_ms`] clock.
static CROWDED_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Milliseconds since this was first called.
fn uptime_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// The workers of one parallel operation.
#[derive(Default)]
struct Crew(Mutex<Vec<Background>>);

impl Crew {
    fn members(&self) -> Vec<Background> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn add(&self, worker: Background) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(worker);
    }

    fn wait_for_all(&self) {
        for worker in self.members() {
            self.wait_for(&worker);
        }
    }

    /// Return when `worker` has ended (or cannot be watched).
    fn wait_for(&self, worker: &Background) {
        #[cfg(windows)]
        {
            if worker.ended_within(PATIENCE_MS) {
                return;
            }
            if !urgent() {
                // Nobody important waits here (see the module header). Look
                // again now and then: this thread may be a worker that is
                // raised itself meanwhile, and then its helpers must follow.
                while !urgent() {
                    if worker.ended_within(20) {
                        return;
                    }
                }
            }
            // The next operation would meet the same crowd: let it start at
            // normal priority instead of losing its patience first. While a
            // stroke is drawn that is once per frame.
            CROWDED_UNTIL.store(uptime_ms() + CROWDED_MS, Ordering::Relaxed);
            // Repeated, because a worker may lower its own priority just after
            // it was raised here (it was only getting started).
            loop {
                self.members().iter().for_each(Background::raise);
                if worker.ended_within(100) {
                    return;
                }
            }
        }
        #[cfg(not(windows))]
        let _ = worker;
    }
}

/// A thread that runs below normal priority, as seen by the threads that may
/// have to wait for it. Create one, give a clone to the thread, and let the
/// thread call [`Background::enter`] first.
#[derive(Clone, Default)]
pub struct Background(Arc<Seat>);

#[derive(Default)]
struct Seat {
    state: Mutex<State>,
    known: Condvar,
    /// How many [`Hurry`] guards are alive.
    hurrying: AtomicUsize,
}

#[derive(Default)]
enum State {
    /// The thread has not come to [`Background::enter`] yet. It still has
    /// normal priority, so it will soon.
    #[default]
    Starting,
    #[cfg(windows)]
    Running(std::os::windows::io::OwnedHandle),
    /// It cannot be raised, so it was not lowered either.
    Unknown,
}

impl Background {
    /// Lower the calling thread's priority, leaving a handle with which a
    /// waiting thread can raise it again.
    pub fn enter(&self) {
        self.enter_as(true);
    }

    /// [`Self::enter`]; without `lower` only the handle is left.
    fn enter_as(&self, lower: bool) {
        #[cfg(windows)]
        let state = win::current_thread().map_or(State::Unknown, State::Running);
        #[cfg(not(windows))]
        let state = {
            let _ = lower;
            State::Unknown
        };
        #[cfg(windows)]
        let lower = lower && matches!(state, State::Running(_));
        // The handle first, then the lower priority: the other way round, this
        // thread could lose the processor while holding the lock that the
        // waiting thread needs to help it.
        *self.0.state.lock().unwrap_or_else(|e| e.into_inner()) = state;
        self.0.known.notify_all();
        #[cfg(windows)]
        if lower && self.0.hurrying.load(Ordering::SeqCst) == 0 {
            enter_background();
        }
    }

    /// Give the thread normal priority until the guard is dropped, for a wait
    /// that is certain to depend on it.
    pub fn hurry(&self) -> Hurry<'_> {
        self.0.hurrying.fetch_add(1, Ordering::SeqCst);
        self.raise();
        Hurry(self)
    }

    fn set_priority(&self, priority: i32) {
        #[cfg(windows)]
        if let State::Running(handle) = &*self.0.state.lock().unwrap_or_else(|e| e.into_inner()) {
            win::set_priority(handle, priority);
        }
        #[cfg(not(windows))]
        let _ = priority;
    }

    fn raise(&self) {
        self.set_priority(0); // THREAD_PRIORITY_NORMAL
    }

    /// Wait until the thread has ended, at most `ms` after it has started.
    /// Also true when that cannot be observed.
    #[cfg(windows)]
    fn ended_within(&self, ms: u32) -> bool {
        use std::os::windows::io::AsRawHandle;
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        while matches!(*state, State::Starting) {
            state = (self.0.known.wait(state)).unwrap_or_else(|e| e.into_inner());
        }
        let handle = match &*state {
            State::Running(handle) => handle.as_raw_handle(),
            _ => return true,
        };
        // The lock need not be held: the handle stays open as long as `self`,
        // because `Running` is never replaced.
        drop(state);
        win::wait(handle, ms)
    }
}

/// See [`Background::hurry`].
pub struct Hurry<'a>(&'a Background);

impl Drop for Hurry<'_> {
    fn drop(&mut self) {
        if self.0.0.hurrying.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.set_priority(-1); // THREAD_PRIORITY_BELOW_NORMAL
        }
    }
}

/// Called first thing on worker thread `index` of a parallel operation.
pub fn enter_worker(index: usize) {
    place_worker(index, assignment(), &Background::default(), true);
}

/// Set the background coordinator and history writer priority. Only
/// the parallel image workers get a physical-core assignment.
pub fn enter_background() {
    #[cfg(windows)]
    // SAFETY: the pseudo-handle names the calling thread.
    unsafe {
        win::SetThreadPriority(win::GetCurrentThread(), win::THREAD_PRIORITY_BELOW_NORMAL);
    }
}

fn place_worker(index: usize, mode: CpuAssignment, itself: &Background, lower: bool) {
    itself.enter_as(lower);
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
#[cfg(any(windows, test))]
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
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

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
        fn DuplicateHandle(
            source_process: *mut c_void,
            source: *mut c_void,
            target_process: *mut c_void,
            target: *mut *mut c_void,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    }

    /// A real handle to the calling thread (`GetCurrentThread` gives a
    /// constant that means "whoever uses it").
    pub fn current_thread() -> Option<OwnedHandle> {
        const DUPLICATE_SAME_ACCESS: u32 = 2;
        let mut handle = std::ptr::null_mut();
        // SAFETY: pseudo-handles of this process and thread, and a valid
        // out-pointer. On success the new handle belongs to us alone.
        unsafe {
            let process = GetCurrentProcess();
            let ok = DuplicateHandle(
                process,
                GetCurrentThread(),
                process,
                &mut handle,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            );
            (ok != 0).then(|| OwnedHandle::from_raw_handle(handle))
        }
    }

    pub fn set_priority(thread: &OwnedHandle, priority: i32) {
        // SAFETY: the handle is open for as long as it is borrowed. A thread
        // that has ended meanwhile makes the call fail, which is fine.
        unsafe { SetThreadPriority(thread.as_raw_handle(), priority) };
    }

    /// Whether the thread has ended, waiting for it at most `ms`. The caller
    /// keeps the handle open. An error counts as ended: the caller then goes
    /// on to the ordinary join, which waits without help.
    pub fn wait(thread: *mut c_void, ms: u32) -> bool {
        const WAIT_TIMEOUT: u32 = 258;
        // SAFETY: an open thread handle, per the contract above.
        unsafe { WaitForSingleObject(thread, ms) != WAIT_TIMEOUT }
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
                // On a busy machine the waiting side may have raised this
                // worker already (see the module header).
                matches!(priority, win::THREAD_PRIORITY_BELOW_NORMAL | 0)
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

    /// Wait until the calling thread has normal priority (which only another
    /// thread can give it here); false when that does not happen.
    #[cfg(windows)]
    fn raised_by_somebody() -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(20) {
            // SAFETY: the pseudo-handle names the calling thread.
            if unsafe { win::GetThreadPriority(win::GetCurrentThread()) } == 0 {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        false
    }

    /// While other programs keep every core busy at normal priority, a lower
    /// one may not run at all, and with it whoever waits for it. Each worker
    /// here ends only once it was raised, so without help this fails.
    #[test]
    #[cfg(windows)]
    fn a_worker_somebody_waits_for_is_raised_to_normal_priority() {
        let joined = snapshot().scope(|scope| {
            let workers: Vec<_> = (0..2).map(|_| scope.spawn(raised_by_somebody)).collect();
            workers.into_iter().all(|w| w.join().unwrap())
        });
        assert!(joined, "join() did not raise the workers");
        // workers nobody joins are waited for at the end of the scope
        let raised = AtomicUsize::new(0);
        snapshot().scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| raised.fetch_add(raised_by_somebody().into(), Ordering::SeqCst));
            }
        });
        assert_eq!(raised.into_inner(), 2);
    }

    /// A background computation (a filter preview) keeps its helpers low: they
    /// must not compete with the workers that redraw the canvas meanwhile.
    #[test]
    #[cfg(windows)]
    fn a_background_thread_does_not_raise_its_workers() {
        let low = || {
            // Longer than any patience, so a raise would have happened.
            std::thread::sleep(std::time::Duration::from_millis(150));
            // SAFETY: the pseudo-handle names the calling thread.
            unsafe { win::GetThreadPriority(win::GetCurrentThread()) }
        };
        let priorities: Vec<_> = std::thread::spawn(move || {
            enter_background();
            snapshot().scope(|scope| {
                let workers: Vec<_> = (0..2).map(|_| scope.spawn(low)).collect();
                workers.into_iter().map(|w| w.join().unwrap()).collect()
            })
        })
        .join()
        .unwrap();
        assert_eq!(priorities, [win::THREAD_PRIORITY_BELOW_NORMAL; 2]);
    }

    #[test]
    #[cfg(windows)]
    fn hurrying_a_background_thread_lasts_as_long_as_the_wait() {
        let background = Background::default();
        let itself = background.clone();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (tell, priority) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            itself.enter();
            while wait.recv().is_ok() {
                // SAFETY: the pseudo-handle names the calling thread.
                tell.send(unsafe { win::GetThreadPriority(win::GetCurrentThread()) })
                    .unwrap();
            }
        });
        let ask = || {
            go.send(()).unwrap();
            priority.recv().unwrap()
        };
        assert_eq!(ask(), win::THREAD_PRIORITY_BELOW_NORMAL);
        let outer = background.hurry();
        assert_eq!(ask(), 0);
        drop(background.hurry());
        assert_eq!(ask(), 0, "another wait is still going on");
        drop(outer);
        assert_eq!(ask(), win::THREAD_PRIORITY_BELOW_NORMAL);
        drop(go);
        thread.join().unwrap();
    }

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
