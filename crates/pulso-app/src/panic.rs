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

/// For the modes Claude Code starts (`--ai-hook`, `--statusline`): from now on a panic shows
/// no message, prints nothing and writes no log. These modes run in the middle of the user's
/// Claude Code session, where Pulso's crash message would be in the way, and anything on
/// standard output or standard error would reach Claude Code.
pub fn silence() {
    std::panic::set_hook(Box::new(|_| {}));
}

/// Runs `work` and stops a panic there; false when it panicked. With [`silence`] before it,
/// the process can still end with exit code 0.
pub fn contained(work: impl FnOnce() + std::panic::UnwindSafe) -> bool {
    std::panic::catch_unwind(work).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_contained() {
        assert!(contained(|| {}));
        assert!(!contained(|| panic!(
            "a hook must not take Claude Code down"
        )));
        // The thread goes on after it.
        assert!(contained(|| {}));
    }
}
