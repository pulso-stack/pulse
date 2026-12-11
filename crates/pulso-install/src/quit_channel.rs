//! Quit channel that works before Tauri starts: a named mutex + event on Windows, a lock file
//! + a request file on macOS. Used by `--quit`, the installer and the uninstaller.

use std::time::Duration;

use crate::error::InstallError;
use crate::os;

/// How long `--quit`, the installer and the uninstaller wait for the running Pulso to end
/// (plan 3.2). Quit in the running Pulso ends the process within this time.
pub const QUIT_WAIT: Duration = Duration::from_secs(15);

/// Called once, on a background thread, when another process asks this one to quit.
pub type QuitHandler = Box<dyn FnOnce() + Send + 'static>;

/// Keeps this process registered as the running Pulso; dropping it releases the registration.
#[derive(Debug)]
pub struct RunningInstance {
    _inner: os::quit::Registration,
}

/// Registers this process as the running Pulso; `Ok(None)` means another Pulso already runs.
pub fn listen(on_quit: QuitHandler) -> Result<Option<RunningInstance>, InstallError> {
    Ok(os::quit::listen(on_quit)?.map(|inner| RunningInstance { _inner: inner }))
}

/// Asks the running Pulso to quit and waits up to `timeout`; `Ok(true)` when none is left.
pub fn request_quit(timeout: Duration) -> Result<bool, InstallError> {
    os::quit::request_quit(timeout)
}

/// True when a Pulso holds the quit channel right now.
pub fn is_running() -> bool {
    os::quit::is_running()
}
