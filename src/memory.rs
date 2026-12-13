// SPDX-FileCopyrightText: 2026 Ruststrap Contributors
//
// SPDX-License-Identifier: MPL-2.0

//! Memory hygiene: handing freed memory back to the OS at the right moments.
//!
//! Measured on Windows, a GUI process that only allocates during bursts
//! (jobs, downloads) keeps the allocator's freed pages and its start-up
//! peak in the working set long after the work is done. Three cheap
//! counters:
//!
//! * tune the allocator once, before anything allocates much (Windows);
//! * trim once after the window and its graphics are up (start-up peak);
//! * from a background thread, call into the allocator and trim the
//!   working set while the UI sits idle between jobs.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use crate::logger;

/// Seconds between idle ticks; a full release every [RELEASE_EVERY] ticks.
const TICK_SECS: u64 = 10;
const RELEASE_EVERY: u32 = 6;

/// How many jobs are running right now (busy flag mirrors of the UI).
static ACTIVE_JOBS: AtomicU32 = AtomicU32::new(0);

/// Scoped marker for UI work: the idle releaser skips full releases while
/// any guard is alive. Cheap and panic-safe; used by `spawn_job`.
pub struct BusyGuard;

impl BusyGuard {
    pub fn new() -> BusyGuard {
        ACTIVE_JOBS.fetch_add(1, Relaxed);
        BusyGuard
    }
}

impl Default for BusyGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        ACTIVE_JOBS.fetch_sub(1, Relaxed);
    }
}

/// Allocator settings for a small idle footprint, set before anything much
/// is allocated. Windows only (Linux keeps the system allocator).
///
/// * commit page memory when it is first touched, not a whole page run up
///   front (most of the saving: start-up touches many size classes once);
/// * return freed memory to the system at once, not a second later.
#[cfg(windows)]
pub fn tune_allocator() {
    // mimalloc v3 option numbers (mimalloc.h `mi_option_e`), matching the
    // libmimalloc-sys 0.1.x bundled mimalloc 3.x.
    const PURGE_DELAY: i32 = 15;
    const PAGE_COMMIT_ON_DEMAND: i32 = 40;
    // SAFETY: option numbers are valid for the bundled mimalloc version.
    unsafe {
        libmimalloc_sys::mi_option_set(PAGE_COMMIT_ON_DEMAND, 1);
        libmimalloc_sys::mi_option_set(PURGE_DELAY, 0);
    }
}

#[cfg(not(windows))]
pub fn tune_allocator() {}

/// How much of this process is in RAM right now (its working set), in MB.
/// 0 when the platform query is unavailable.
pub fn working_set_mb() -> u64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set: usize,
            working_set: usize,
            quota_peak_paged_pool: usize,
            quota_paged_pool: usize,
            quota_peak_non_paged_pool: usize,
            quota_non_paged_pool: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn K32GetProcessMemoryInfo(
                process: isize,
                counters: *mut Counters,
                cb: u32,
            ) -> i32;
        }
        let mut c = Counters {
            cb: std::mem::size_of::<Counters>() as u32,
            ..Default::default()
        };
        // SAFETY: `c` is a correctly sized PROCESS_MEMORY_COUNTERS for this call.
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0 {
            return (c.working_set / (1024 * 1024)) as u64;
        }
        return 0;
    }
    #[cfg(not(windows))]
    {
        let statm = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
        let fields: Vec<&str> = statm.split_whitespace().collect();
        let pages: u64 = fields.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
        pages * 4 / 1024
    }
}

/// Hand memory the allocator is holding but not using back to the system.
/// Cheap when there is nothing to return; safe to call any time.
pub fn release_unused_memory() {
    #[cfg(windows)]
    // SAFETY: no allocation between now and the collect call below.
    unsafe {
        libmimalloc_sys::mi_collect(true)
    };
    trim_working_set();
}

/// Hand back the free pages currently mapped into the process.
#[cfg(windows)]
fn trim_working_set() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetProcessWorkingSetSize(process: isize, min: usize, max: usize) -> i32;
    }
    // SAFETY: (-1, -1) is the documented "empty the working set" request for
    // the calling process; it changes no limits and no pages are lost.
    unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// On glibc, C libraries (the graphics driver, fontconfig) allocate with
/// malloc, which keeps what they free for reuse; this hands those pages
/// back too. Cheap no-op elsewhere.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_working_set() {
    // SAFETY: malloc_trim only releases free memory; any thread may call it.
    unsafe {
        libc::malloc_trim(0);
    }
}

#[cfg(not(any(windows, all(target_os = "linux", target_env = "gnu"))))]
fn trim_working_set() {}

/// First trim shortly after the window and its graphics come up: loading
/// the graphics driver touches memory nothing touches again. Runs on a
/// thread of its own so the first frame never waits for it.
pub fn trim_after_graphics_setup() {
    std::thread::Builder::new()
        .name("ruststrap-trim".into())
        .stack_size(64 * 1024)
        .spawn(|| {
            std::thread::sleep(Duration::from_millis(1500));
            release_unused_memory();
        })
        .ok();
}

/// Background releaser for a UI that sits idle between jobs: a window with
/// nothing to do may not call into the allocator for a long time, so freed
/// pages stay in RAM. Every tick nudges the allocator (cheap when there is
/// nothing to hand back); every [RELEASE_EVERY] idle ticks does a full
/// release and logs the working set so the effect is verifiable.
pub fn start_idle_releaser() {
    std::thread::Builder::new()
        .name("idle-memory".into())
        .stack_size(64 * 1024)
        .spawn(|| {
            let mut idle_ticks = 0u32;
            loop {
                std::thread::sleep(Duration::from_secs(TICK_SECS));
                #[cfg(windows)]
                // SAFETY: no allocation between now and the collect call.
                unsafe {
                    libmimalloc_sys::mi_collect(false)
                };
                if ACTIVE_JOBS.load(Relaxed) > 0 {
                    idle_ticks = 0;
                    continue;
                }
                idle_ticks += 1;
                if idle_ticks.is_multiple_of(RELEASE_EVERY) {
                    let before = working_set_mb();
                    release_unused_memory();
                    logger::info(&format!(
                        "Memory: released unused pages (working set {before} -> {} MB)",
                        working_set_mb()
                    ));
                }
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_set_is_reported_or_zero() {
        // Either a real value or 0 (unsupported platform); never a panic.
        let value = working_set_mb();
        assert!(value < 64 * 1024);
    }

    #[test]
    fn busy_guard_counts() {
        assert_eq!(ACTIVE_JOBS.load(Relaxed), 0);
        {
            let _guard = BusyGuard::new();
            assert_eq!(ACTIVE_JOBS.load(Relaxed), 1);
        }
        assert_eq!(ACTIVE_JOBS.load(Relaxed), 0);
    }

    #[test]
    fn release_is_safe_to_call() {
        release_unused_memory();
    }
}
