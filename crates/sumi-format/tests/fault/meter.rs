//! A counting allocator, so a test can assert how much memory a reader asked
//! for. Only binaries that install it (see [`Metered`]) get numbers.
//!
//! It counts requested bytes, not resident ones: `vec![0; 1 << 30]` counts in
//! full although Windows only commits it. That is intended — a reader that
//! reserves a gigabyte because a header field said so is the bug being looked
//! for.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// Requests that would take the process above this fail, which aborts the
/// test instead of dragging the whole machine into swapping.
const HARD_CAP: usize = 3 << 30;

/// Install with `#[global_allocator] static A: Metered = Metered;`.
pub struct Metered;

fn grow(bytes: usize) -> bool {
    let live = LIVE.fetch_add(bytes, Relaxed) + bytes;
    if live > HARD_CAP {
        LIVE.fetch_sub(bytes, Relaxed);
        return false;
    }
    PEAK.fetch_max(live, Relaxed);
    true
}

// SAFETY: every call is forwarded to `System` with its arguments unchanged;
// the counters do not touch the memory.
unsafe impl GlobalAlloc for Metered {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !grow(layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: same contract as this function.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if !grow(layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: same contract as this function.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        // SAFETY: same contract as this function.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size > layout.size() && !grow(new_size - layout.size()) {
            return std::ptr::null_mut();
        }
        if new_size < layout.size() {
            LIVE.fetch_sub(layout.size() - new_size, Relaxed);
        }
        // SAFETY: same contract as this function.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

/// Tests in one binary run on several threads but share the counters, so
/// everything measured takes this lock.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

pub fn exclusive() -> std::sync::MutexGuard<'static, ()> {
    // A failed test poisons the lock; the next test may still measure.
    ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
}

/// The result of `f` and the most memory it held above what was live before.
/// Call it while holding [`exclusive`].
pub fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let value = f();
    (value, PEAK.load(Relaxed).saturating_sub(before))
}
