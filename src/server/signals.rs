use crate::*;

pub(crate) const SIGINT: c_int = 2;
pub(crate) const SIGTERM: c_int = 15;

pub(crate) static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
unsafe extern "C" {
    fn signal(signal: c_int, handler: *mut c_void) -> *mut c_void;
}
extern "C" fn request_shutdown(_signal: c_int) {
    crate::deployment_retirement::begin();
    SHUTDOWN_REQUESTED.store(true, Ordering::Relaxed);
}

pub(crate) fn install_signal_handlers() {
    #[cfg(unix)]
    unsafe {
        let handler = request_shutdown as *const () as *mut c_void;
        signal(SIGTERM, handler);
        signal(SIGINT, handler);
    }
}
