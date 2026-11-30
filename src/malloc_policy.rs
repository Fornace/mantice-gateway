//! glibc malloc policy for a many-threaded, body-buffering gateway.
//!
//! With glibc defaults a 256-worker process opens up to 8 × cores arenas
//! (113 observed on the 16-core production host within eight minutes) and
//! raises its mmap threshold after the first large frees. Multi-megabyte
//! request bodies then land inside per-thread arenas, which never hand
//! memory back, so resident memory grows by roughly 30 MB per minute until
//! the cgroup `MemoryHigh` throttle wedges the process in reclaim while it
//! still reports `active`. Observed in production on 2026-09-08.
//!
//! Pinning the thresholds disables the dynamic growth and keeps every large
//! body on `mmap`, which the kernel reclaims on free. Capping arenas bounds
//! the fragmentation that remains. Operators keep the last word: when any
//! `MALLOC_*` variable is present in the environment glibc has already
//! applied it at startup and this module does nothing.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(crate) fn apply() {
    use std::ffi::c_int;

    /// Arena cap: enough to keep allocator contention off the request path
    /// on a 16-core host, small enough that fragmentation stays bounded.
    const ARENA_MAX: c_int = 8;
    /// Allocations at or above this size bypass arenas and use `mmap`.
    const MMAP_THRESHOLD_BYTES: c_int = 1 << 20;
    /// Free heap top above this size is returned to the kernel.
    const TRIM_THRESHOLD_BYTES: c_int = 4 << 20;

    unsafe extern "C" {
        fn mallopt(param: c_int, value: c_int) -> c_int;
    }
    // Parameter numbers from glibc `malloc.h` (verified on glibc 2.39).
    const M_TRIM_THRESHOLD: c_int = -1;
    const M_MMAP_THRESHOLD: c_int = -3;
    const M_ARENA_MAX: c_int = -8;

    if std::env::vars_os().any(|(name, _)| name.to_string_lossy().starts_with("MALLOC_")) {
        return;
    }
    // SAFETY: `mallopt` only writes allocator tunables; it is called once,
    // before worker threads exist, with constants glibc documents as valid.
    let applied = unsafe {
        mallopt(M_ARENA_MAX, ARENA_MAX) == 1
            && mallopt(M_MMAP_THRESHOLD, MMAP_THRESHOLD_BYTES) == 1
            && mallopt(M_TRIM_THRESHOLD, TRIM_THRESHOLD_BYTES) == 1
    };
    if applied {
        eprintln!(
            "malloc policy: arena_max={ARENA_MAX} mmap_threshold={MMAP_THRESHOLD_BYTES} trim_threshold={TRIM_THRESHOLD_BYTES}"
        );
    } else {
        eprintln!("malloc policy: mallopt rejected a tunable; running with glibc defaults");
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub(crate) fn apply() {}
