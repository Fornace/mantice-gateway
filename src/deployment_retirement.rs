//! Process retirement is separate from provider request timeouts.
use std::cell::Cell;
use std::ffi::{c_int, c_long};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const MAX_RETIREMENT: Duration = Duration::from_secs(30);
// Leave time for protocol failure terminals and worker teardown before systemd kills us.
pub const TERMINAL_RESERVE: Duration = Duration::from_secs(2);
const INTERRUPT_AFTER: Duration = MAX_RETIREMENT.saturating_sub(TERMINAL_RESERVE);
static STARTED_NS: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
struct Timespec {
    seconds: c_long,
    nanos: c_long,
}
unsafe extern "C" {
    fn clock_gettime(clock: c_int, value: *mut Timespec) -> c_int;
}

// clock_gettime(CLOCK_MONOTONIC) is async-signal-safe. No locks or allocation in SIGTERM.
fn now_ns() -> u64 {
    #[cfg(target_os = "macos")]
    const MONOTONIC: c_int = 6;
    #[cfg(not(target_os = "macos"))]
    const MONOTONIC: c_int = 1;
    let mut value = Timespec {
        seconds: 0,
        nanos: 0,
    };
    if unsafe { clock_gettime(MONOTONIC, &mut value) } != 0 {
        // A missing retirement clock must never leave requests draining forever.
        std::process::abort();
    }
    (value.seconds as u64 * 1_000_000_000 + value.nanos as u64).max(1)
}

pub fn begin() {
    let _ = STARTED_NS.compare_exchange(0, now_ns(), Ordering::AcqRel, Ordering::Acquire);
}

pub fn begun() -> bool {
    STARTED_NS.load(Ordering::Acquire) != 0
}

thread_local! {
    static REQUEST: Cell<bool> = const { Cell::new(false) };
}

/// Propagate retirement to synchronous adapters on this client worker, not background maintenance.
pub struct RequestScope(bool);
impl RequestScope {
    pub fn enter() -> Self {
        Self(REQUEST.with(|request| request.replace(true)))
    }
}
impl Drop for RequestScope {
    fn drop(&mut self) {
        REQUEST.with(|request| request.set(self.0));
    }
}

pub fn interrupted() -> bool {
    REQUEST.with(|request| request.get()) && expired(INTERRUPT_AFTER)
}

pub fn expired(after: Duration) -> bool {
    let started = STARTED_NS.load(Ordering::Acquire);
    started != 0 && now_ns().saturating_sub(started) >= after.as_nanos() as u64
}
