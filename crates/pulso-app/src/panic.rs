//! Panic hook: every panic reaches the log (with its thread) before anything else happens.
//! Worker threads are restarted by their owners (the phone loop catches its own panics). A
//! panic on the main thread ends the app: the user gets the native crash message, and the
//! phone is put back from the journal by the next start.

use crate::{native, status};

/// Installs the hook; the default hook still runs afterwards (debug builds print there).
pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let current = std::thread::current();
        let name = current.name().unwrap_or("unnamed");
        log::error!("panic in thread {name}: {info}");
        log::logger().flush();
        if name == "main" {
            native::tell(status::CRASHED);
        }
        default(info);
    }));
}
